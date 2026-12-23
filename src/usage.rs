mod store;
#[cfg(test)]
mod tests;

use crate::{
    activity::{Visit, write_json},
    history::Period,
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io, path::Path};
use store::{Day, Store};
use time::{Date, Duration, OffsetDateTime};

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Tracking {
    #[default]
    Off,
    On,
    Paused,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
pub struct Settings {
    pub tracking: Tracking,
    pub background: bool,
}

impl Settings {
    pub fn load(history: &Path) -> Self {
        fs::read(history.with_file_name("usage-settings.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, history: &Path) -> io::Result<()> {
        write_json(&history.with_file_name("usage-settings.json"), self)
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct Total {
    pub app: String,
    pub ms: u64,
    pub visits: u32,
}

#[derive(Default)]
pub struct Report {
    pub apps: Vec<Total>,
    pub visits: Vec<Visit>,
    pub switches: u64,
    pub days: [u64; 31],
}

impl Report {
    pub fn load(history: &Path, period: Period, date: Date) -> io::Result<Self> {
        let mut report = Self::default();
        let mut apps = BTreeMap::<String, Total>::new();
        let start = period.start(date);
        for i in 0..period.length(start) {
            let day = store::read(history, start + Duration::days(i.into()))?;
            if period == Period::Day {
                for [id, start_ms, length] in day.trace.unwrap_or_default() {
                    report.visits.push(Visit {
                        app: day.apps[id as usize].app.clone(),
                        start_ms,
                        end_ms: start_ms + length,
                    });
                }
            }
            report.switches += u64::from(day.switches);
            for app in day.apps {
                report.days[i as usize] += app.ms;
                let total = apps.entry(app.app.clone()).or_default();
                total.app = app.app;
                total.ms += app.ms;
                total.visits += app.visits;
            }
        }
        report.apps = apps.into_values().collect();
        report.apps.sort_by_key(|app| std::cmp::Reverse(app.ms));
        Ok(report)
    }
}

// Foreground callbacks only enqueue changes. Checkpointing, not the hook, does file I/O.
pub struct Log {
    store: Store,
    date: Date,
    day: Day,
    dirty: bool,
    since: OffsetDateTime,
    app: Option<String>,
    continuing: bool,
    previous: Option<usize>,
    changes: Vec<(OffsetDateTime, Change)>,
}

pub enum Change {
    Foreground(Option<String>),
    Pause,
}

impl Log {
    pub fn maintain(history: &Path, today: Date) -> io::Result<()> {
        Store::open(history, today).map(|_| ())
    }

    pub fn open(history: &Path, now: OffsetDateTime) -> io::Result<Self> {
        let date = now.date();
        Ok(Self {
            store: Store::open(history, date)?,
            day: store::read(history, date)?,
            date,
            dirty: false,
            since: now,
            app: None,
            continuing: false,
            previous: None,
            changes: Vec::new(),
        })
    }

    pub fn change(&mut self, at: OffsetDateTime, change: Change) {
        self.changes.push((at, change));
    }

    pub fn flush(&mut self, now: OffsetDateTime) -> io::Result<()> {
        for (at, change) in std::mem::take(&mut self.changes) {
            let paused = matches!(change, Change::Pause);
            let app = match change {
                Change::Foreground(ref app) if *app == self.app => continue,
                Change::Foreground(app) => app,
                Change::Pause => None,
            };
            self.advance(at.max(self.since).min(now))?;
            if paused {
                self.previous = None;
            }
            self.app = app;
            self.continuing = false;
        }
        self.advance(now)?;
        self.save()
    }

    fn save(&mut self) -> io::Result<()> {
        if self.dirty {
            self.store.save(self.date, &mut self.day)?;
            self.dirty = false;
        }
        Ok(())
    }

    fn advance(&mut self, now: OffsetDateTime) -> io::Result<()> {
        // Split at local midnight even if a single foreground visit spans both days.
        if now.date() != self.date {
            if now.date() > self.date {
                let midnight = self
                    .date
                    .next_day()
                    .unwrap()
                    .midnight()
                    .assume_offset(self.since.offset());
                self.record_until(midnight.min(now));
            }
            self.save()?;
            self.store.expire(now.date())?;
            self.date = now.date();
            self.day = self.store.read(self.date)?;
            self.continuing = false;
            self.previous = None;
            self.since = now
                .date()
                .midnight()
                .assume_offset(now.offset())
                .max(self.since)
                .min(now);
        }
        self.record_until(now);
        Ok(())
    }

    fn record_until(&mut self, end: OffsetDateTime) {
        let start = self.since;
        self.since = end;
        let Some(app) = &self.app else { return };
        let length = (end.unix_timestamp_nanos().div_euclid(1_000_000)
            - start.unix_timestamp_nanos().div_euclid(1_000_000))
        .clamp(0, 86_400_000) as u32;
        if length == 0 {
            return;
        }
        let id = self
            .day
            .apps
            .iter()
            .position(|a| a.app == *app)
            .unwrap_or_else(|| {
                self.day.apps.push(Total {
                    app: app.clone(),
                    ..Total::default()
                });
                self.day.apps.len() - 1
            });
        let total = &mut self.day.apps[id];
        total.ms += u64::from(length);
        if !self.continuing {
            total.visits += 1;
            if self.previous.is_some_and(|prev| prev != id) {
                self.day.switches += 1;
            }
        }
        if let Some(trace) = &mut self.day.trace {
            if self.continuing
                && let Some(last) = trace.last_mut()
            {
                last[2] += length;
            } else {
                let start_ms = (start.time() - time::Time::MIDNIGHT).whole_milliseconds() as u32;
                trace.push([id as u32, start_ms, length]);
            }
        }
        self.continuing = true;
        self.previous = Some(id);
        self.dirty = true;
    }
}
