use super::{Apartment, tr, wide};
use std::{
    fs, io,
    path::Path,
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};
use windows::{
    Foundation::Collections::IVectorView,
    Media::SpeechSynthesis::{
        IInstalledVoicesStatic, SpeechSynthesizer, VoiceGender, VoiceInformation,
    },
    Storage::Streams::DataReader,
    Win32::System::WinRT::RO_INIT_MULTITHREADED,
    core::{HSTRING, Interface, Result, Type, factory},
};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Media::Audio::*,
    UI::WindowsAndMessaging::*,
};

pub const REMINDER: &str = "Notification.Reminder";
pub const PREFERENCE: &str = "completion-sound.txt";
pub const FAILED: u32 = WM_APP + 3;

fn installed_voices() -> Result<IVectorView<VoiceInformation>> {
    // windows-rs 0.58 caches AllVoices' factory past the last apartment's shutdown.
    let factory = factory::<SpeechSynthesizer, IInstalledVoicesStatic>()?;
    let mut voices = null_mut();
    unsafe {
        (factory.vtable().AllVoices)(factory.as_raw(), &mut voices).ok()?;
        IVectorView::from_abi(voices)
    }
}

#[derive(Clone)]
pub struct Sound {
    id: String,
    pub label: String,
    phrase: Option<&'static str>,
}

impl Sound {
    fn reminder() -> Self {
        Self {
            id: REMINDER.into(),
            label: tr("Chime (default)", "提示音（默认）").into(),
            phrase: None,
        }
    }

    fn voice(voice: VoiceInformation) -> Option<Self> {
        let language = voice.Language().ok()?.to_string().to_ascii_lowercase();
        let (language, phrase) = if language.starts_with("en-") {
            (
                tr("English", "英语"),
                "Focus session complete. Time for a break.",
            )
        } else if matches!(language.as_str(), "zh-cn" | "zh-tw" | "zh-sg") {
            (tr("Mandarin", "普通话"), "专注结束，休息一下吧。")
        } else {
            return None;
        };
        let gender = if voice.Gender().ok()? == VoiceGender::Female {
            tr("Female", "女")
        } else {
            tr("Male", "男")
        };
        let name = voice.DisplayName().ok()?.to_string();
        let name = name.strip_prefix("Microsoft ").unwrap_or(&name);
        Some(Self {
            id: voice.Id().ok()?.to_string(),
            label: format!("{name} · {language} · {gender}"),
            phrase: Some(phrase),
        })
    }

    pub fn choices() -> Vec<Self> {
        let mut choices = vec![Self::reminder()];
        for number in 1..=10 {
            let mut id = String::from("Notification.Looping.Alarm");
            if number > 1 {
                id.push_str(&number.to_string());
            }
            choices.push(Self {
                id,
                label: format!("{} {number}", tr("Alarm", "闹铃")),
                phrase: None,
            });
        }
        if let Ok(_apartment) = Apartment::ui()
            && let Ok(voices) = installed_voices()
        {
            choices.extend(voices.into_iter().filter_map(Self::voice));
        }
        choices
    }

    pub fn load(history: &Path) -> Self {
        if let Ok(id) = fs::read_to_string(history.with_file_name(PREFERENCE))
            && let Some(sound) = Self::choices().into_iter().find(|s| s.id == id.trim())
        {
            return sound;
        }
        Self::reminder()
    }

    pub fn save(&self, history: &Path) -> io::Result<()> {
        if let Some(parent) = history.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(history.with_file_name(PREFERENCE), &self.id)
    }

    pub fn event(&self) -> Option<&str> {
        self.phrase.is_none().then_some(&self.id)
    }

    pub fn pick(&self, hwnd: HWND, button: HWND) -> Option<Self> {
        let choices = Self::choices();
        unsafe {
            let mut rect = RECT::default();
            GetWindowRect(button, &mut rect);
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return None;
            }
            for (index, choice) in choices.iter().enumerate() {
                if index > 0 && choice.phrase.is_some() && choices[index - 1].phrase.is_none() {
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                let flags = if choice.id == self.id {
                    MF_CHECKED
                } else {
                    MF_STRING
                };
                let text = wide(&choice.label.replace('&', "&&"));
                AppendMenuW(menu, flags, index + 1, text.as_ptr());
            }
            let command = TrackPopupMenuEx(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                rect.left,
                rect.bottom,
                hwnd,
                null(),
            );
            DestroyMenu(menu);
            choices.into_iter().nth((command as usize).checked_sub(1)?)
        }
    }
}

fn speech_wave(id: &str, phrase: &str) -> Result<Vec<u8>> {
    let _apartment = Apartment::new(RO_INIT_MULTITHREADED)?;
    let voice = installed_voices()?
        .into_iter()
        .find(|v| v.Id().is_ok_and(|value| value == id))
        .ok_or_else(windows::core::Error::empty)?;
    let synth = SpeechSynthesizer::new()?;
    synth.SetVoice(&voice)?;
    let stream = synth
        .SynthesizeTextToStreamAsync(&HSTRING::from(phrase))?
        .get()?;
    let size = u32::try_from(stream.Size()?).map_err(|_| windows::core::Error::empty())?;
    let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0)?)?;
    if reader.LoadAsync(size)?.get()? != size {
        return Err(windows::core::Error::empty());
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}

#[derive(Default)]
pub struct Player {
    generation: Arc<AtomicUsize>,
}

impl Player {
    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        unsafe { PlaySoundW(null(), null_mut(), 0) };
    }

    pub fn play(
        &self,
        sound: Sound,
        failed: impl FnOnce() + Send + 'static,
    ) -> io::Result<thread::JoinHandle<bool>> {
        self.stop();
        let generation = self.generation.clone();
        let request = generation.load(Ordering::Relaxed);
        thread::Builder::new().spawn(move || {
            let wave = sound
                .phrase
                .and_then(|text| speech_wave(&sound.id, text).ok());
            // A later preview or the session deadline can supersede pending synthesis.
            if generation.load(Ordering::Relaxed) != request {
                return false;
            }
            // Synchronous playback keeps the WAVE buffer alive on this worker.
            let flags = SND_SYNC | SND_NODEFAULT | SND_SYSTEM;
            let tone = |event| unsafe {
                PlaySoundW(wide(event).as_ptr(), null_mut(), flags | SND_ALIAS) != 0
            };
            let played = match sound.event() {
                Some(event) => tone(event),
                None => wave.is_some_and(|bytes| {
                    bytes.starts_with(b"RIFF")
                        && unsafe {
                            PlaySoundW(bytes.as_ptr().cast(), null_mut(), flags | SND_MEMORY) != 0
                        }
                }),
            };
            if !played
                && generation.load(Ordering::Relaxed) == request
                && (sound.id == REMINDER || !tone(REMINDER))
            {
                failed();
            }
            played
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sound_choices_can_reopen_after_the_ui_thread_exits() {
        let choices = || {
            thread::spawn(|| {
                Sound::choices()
                    .into_iter()
                    .map(|s| s.id)
                    .collect::<Vec<_>>()
            })
            .join()
            .unwrap()
        };
        let first = choices();
        assert_eq!(choices(), first);
    }

    #[test]
    fn unavailable_voice_reverts_to_chime_without_changing_history() {
        let directory = std::env::temp_dir().join(format!("focus-sound-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let history = directory.join("sessions.csv");
        let preference = directory.join(PREFERENCE);
        fs::write(&preference, "uninstalled voice").unwrap();
        assert_eq!(Sound::load(&history).event(), Some(REMINDER));
        assert!(!history.exists());
        fs::remove_file(preference).unwrap();
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    #[ignore = "Requires installed Windows voices; synthesizes in memory without playing audio"]
    fn installed_voices_generate_audio() -> Result<()> {
        let _apartment = Apartment::ui()?;
        let directory = std::env::temp_dir().join(format!("focus-voices-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("sessions.csv");
        let choices = Sound::choices();
        let mut voices = 0;
        for sound in &choices {
            if let Some(phrase) = sound.phrase {
                sound.save(&path).unwrap();
                let saved = Sound::load(&path);
                assert_eq!(saved.id, sound.id);
                assert!(saved.event().is_none());
                let wave = thread::spawn(move || speech_wave(&saved.id, phrase))
                    .join()
                    .unwrap()?;
                assert!(wave.starts_with(b"RIFF") && wave.len() > 44);
                assert_eq!(&wave[8..12], b"WAVE");
                println!("{}: {} bytes", sound.label, wave.len());
                voices += 1;
            }
        }
        if voices > 0 {
            fs::remove_file(directory.join(PREFERENCE)).unwrap();
        }
        fs::remove_dir(directory).unwrap();
        assert!(voices > 0);
        println!("{} tones, {voices} voices", choices.len() - voices);
        Ok(())
    }

    #[test]
    #[ignore = "Plays one chime without sending a notification"]
    fn audible_chime_preview() {
        preview(Sound::reminder());
    }

    #[test]
    #[ignore = "Plays one installed voice without sending a notification"]
    fn audible_voice_preview() -> Result<()> {
        // Keep the UI apartment alive while the worker uses the cached speech factory.
        let _apartment = Apartment::ui()?;
        let voice = Sound::choices()
            .into_iter()
            .find(|s| s.phrase.is_some())
            .unwrap();
        preview(voice);
        Ok(())
    }

    fn preview(sound: Sound) {
        println!("Preview: {}", sound.label);
        assert!(
            Player::default()
                .play(sound, || panic!("Playback failed"))
                .unwrap()
                .join()
                .unwrap()
        );
    }
}
