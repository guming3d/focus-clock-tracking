use object::{
    Architecture, BinaryFormat, Endianness, RelocationEncoding, RelocationFlags, RelocationKind,
    SectionKind,
    write::{Object, Relocation},
};
use std::{env, error::Error, fs, path::Path};

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const SUBDIRECTORY: u32 = 1 << 31;

// PE resource directories have a 16-byte header followed by sorted numeric entries.
fn directory(data: &mut Vec<u8>, count: u16) -> usize {
    let start = data.len();
    data.extend([0; 14]);
    data.extend(count.to_le_bytes());
    data.resize(data.len() + 8 * usize::from(count), 0);
    start
}

fn entry(data: &mut [u8], dir: usize, index: usize, id: u32, target: u32) {
    let pos = dir + 16 + index * 8;
    data[pos..pos + 4].copy_from_slice(&id.to_le_bytes());
    data[pos + 4..pos + 8].copy_from_slice(&target.to_le_bytes());
}

fn main() -> Result<(), Box<dyn Error>> {
    let path = Path::new("assets").join("focus-clock.ico");
    println!("cargo::rerun-if-changed={}", path.display());
    let ico = fs::read(path)?;
    assert_eq!(&ico[..4], &[0, 0, 1, 0], "expected a Windows icon");
    let count = u16::from_le_bytes(ico[4..6].try_into()?);
    assert!(count > 0, "the icon must contain at least one image");

    // In an EXE the icon group refers to individual RT_ICON IDs, not file offsets.
    let mut group = ico[..6].to_vec();
    let mut images = Vec::new();
    for id in 1..=count {
        let pos = 6 + 16 * usize::from(id - 1);
        let size = u32::from_le_bytes(ico[pos + 8..pos + 12].try_into()?) as usize;
        let offset = u32::from_le_bytes(ico[pos + 12..pos + 16].try_into()?) as usize;
        images.push(&ico[offset..offset + size]);
        group.extend(&ico[pos..pos + 12]);
        group.extend(id.to_le_bytes());
    }

    // Build the type -> ID -> neutral language tree without requiring rc.exe or windres.
    let mut data = Vec::new();
    let mut relocations = Vec::new();
    let root = directory(&mut data, 2);
    let groups = [group.as_slice()];
    for (index, (kind, resources)) in [(RT_ICON, images.as_slice()), (RT_GROUP_ICON, &groups[..])]
        .into_iter()
        .enumerate()
    {
        let ids = directory(&mut data, resources.len() as u16);
        entry(&mut data, root, index, kind, SUBDIRECTORY | ids as u32);
        for (i, bytes) in resources.iter().enumerate() {
            let languages = directory(&mut data, 1);
            entry(
                &mut data,
                ids,
                i,
                i as u32 + 1,
                SUBDIRECTORY | languages as u32,
            );
            let descriptor = data.len();
            entry(&mut data, languages, 0, 0, descriptor as u32);
            data.extend([0; 16]);
            data[descriptor + 4..descriptor + 8]
                .copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            relocations.push((descriptor, data.len()));
            data.extend_from_slice(bytes);
            data.resize(data.len().next_multiple_of(4), 0);
        }
    }

    let arch = match env::var("CARGO_CFG_TARGET_ARCH")?.as_str() {
        "x86_64" => Architecture::X86_64,
        "x86" => Architecture::I386,
        "aarch64" => Architecture::Aarch64,
        other => return Err(format!("unsupported Windows architecture: {other}").into()),
    };
    let mut obj = Object::new(BinaryFormat::Coff, arch, Endianness::Little);
    let section = obj.add_section(vec![], b".rsrc".to_vec(), SectionKind::ReadOnlyData);
    obj.set_section_data(section, data, 4);
    let symbol = obj.section_symbol(section);
    // Only the payload pointers are image-relative; the linker supplies the section RVA.
    for (descriptor, payload) in relocations {
        obj.add_relocation(
            section,
            Relocation {
                offset: descriptor as u64,
                symbol,
                addend: payload as i64,
                flags: RelocationFlags::Generic {
                    kind: RelocationKind::ImageOffset,
                    encoding: RelocationEncoding::Generic,
                    size: 32,
                },
            },
        )?;
    }
    let output = Path::new(&env::var_os("OUT_DIR").unwrap()).join("leaf.obj");
    fs::write(&output, obj.write()?)?;
    println!("cargo::rustc-link-arg={}", output.display());
    Ok(())
}
