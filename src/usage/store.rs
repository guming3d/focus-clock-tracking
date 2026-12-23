use super::Total;
use crate::activity::write_bytes;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
use time::{Date, Duration, format_description::well_known::Iso8601};

const TRACE_DAYS: i64 = 90;
const SUMMARY_MONTHS: i32 = 12;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const BLOCK: u64 = 4096;

#[derive(Serialize, Deserialize)]
pub(super) struct Day {
    pub apps: Vec<Total>,
    pub switches: u32,
    // Each interval is [index into apps, local start ms, elapsed ms]. None = totals only.
    pub trace: Option<Vec<[u32; 3]>>,
}

fn load(path: &Path) -> io::Result<Day> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(Day {
                apps: Vec::new(),
                switches: 0,
                trace: Some(Vec::new()),
            });
        }
        Err(e) => return Err(e),
    };
    let day: Day = serde_json::from_slice(&bytes)?;
    if day.switches > 86_400_000
        || day
            .apps
            .iter()
            .any(|a| a.app.is_empty() || a.ms > u32::MAX.into() || a.visits > 86_400_000)
        || day.trace.iter().flatten().any(|&[id, start, ms]| {
            id as usize >= day.apps.len() || start >= 86_400_000 || ms == 0 || ms > 172_800_000
        })
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(day)
}

pub(super) fn read(history: &Path, date: Date) -> io::Result<Day> {
    load(&history.with_file_name("usage").join(format!("{date}.json")))
}

// Account for small files too, not just the serialized bytes.
fn allocated(bytes: u64) -> u64 {
    bytes.next_multiple_of(BLOCK)
}

pub(super) struct Store {
    directory: PathBuf,
    files: BTreeMap<Date, u64>,
    pub(super) budget: u64,
}

impl Store {
    pub fn open(history: &Path, today: Date) -> io::Result<Self> {
        let mut store = Self {
            directory: history.with_file_name("usage"),
            files: BTreeMap::new(),
            budget: MAX_BYTES,
        };
        if store.directory.try_exists()? {
            for entry in fs::read_dir(&store.directory)? {
                let entry = entry?;
                let name = entry.file_name();
                if let Some((stem, suffix)) = name.to_str().and_then(|s| s.split_once('.'))
                    && let Ok(date) = Date::parse(stem, &Iso8601::DEFAULT)
                    && stem == date.to_string()
                    && entry.file_type()?.is_file()
                {
                    if suffix == "json" {
                        store.files.insert(date, allocated(entry.metadata()?.len()));
                    } else if suffix
                        .strip_suffix(".tmp")
                        .is_some_and(|pid| pid.parse::<u32>().is_ok())
                    {
                        // Only one instance writes here; an interrupted atomic save left this copy.
                        fs::remove_file(entry.path())?;
                    }
                }
            }
            store.expire(today)?;
        }
        Ok(store)
    }

    fn path(&self, date: Date) -> PathBuf {
        self.directory.join(format!("{date}.json"))
    }

    pub fn read(&self, date: Date) -> io::Result<Day> {
        load(&self.path(date))
    }

    fn remove(&mut self, date: Date) -> io::Result<()> {
        fs::remove_file(self.path(date))?;
        self.files.remove(&date);
        Ok(())
    }

    fn summarize(&mut self, date: Date) -> io::Result<()> {
        let mut day = self.read(date)?;
        if day.trace.take().is_some() {
            self.write(date, &serde_json::to_vec(&day)?)?;
        }
        Ok(())
    }

    pub fn expire(&mut self, today: Date) -> io::Result<()> {
        let month = |d: Date| d.year() * 12 + i32::from(d.month() as u8);
        let end = today - Duration::days(TRACE_DAYS);
        let old: Vec<_> = self.files.range(..=end).map(|(&d, _)| d).collect();
        for date in old {
            let age = month(today) - month(date);
            if age > SUMMARY_MONTHS || (age == SUMMARY_MONTHS && date.day() <= today.day()) {
                self.remove(date)?;
            } else {
                self.summarize(date)?;
            }
        }
        Ok(())
    }

    fn write(&mut self, date: Date, bytes: &[u8]) -> io::Result<()> {
        write_bytes(&self.path(date), bytes)?;
        self.files.insert(date, allocated(bytes.len() as u64));
        Ok(())
    }

    fn fits(&self, date: Date, bytes: &[u8]) -> bool {
        let size = allocated(bytes.len() as u64);
        let mut total = size;
        let mut largest = size;
        for (&day, &length) in &self.files {
            if day != date {
                total += length;
                largest = largest.max(length);
            }
        }
        // Leave room for the temporary file used for an atomic replacement.
        total + largest <= self.budget
    }

    pub fn save(&mut self, date: Date, day: &mut Day) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(day)?;
        if self.fits(date, &bytes) {
            return self.write(date, &bytes);
        }
        let others: Vec<_> = self.files.keys().copied().filter(|&d| d != date).collect();
        for &old in &others {
            if self.files[&old] > BLOCK {
                self.summarize(old)?;
                if self.fits(date, &bytes) {
                    return self.write(date, &bytes);
                }
            }
        }
        day.trace = None;
        bytes = serde_json::to_vec(day)?;
        if allocated(bytes.len() as u64) * 2 > self.budget {
            return Err(io::ErrorKind::StorageFull.into());
        }
        for old in others {
            if self.fits(date, &bytes) {
                break;
            }
            self.remove(old)?;
        }
        self.write(date, &bytes)
    }
}
