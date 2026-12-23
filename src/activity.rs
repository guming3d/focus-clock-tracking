use crate::history::Session;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

const SETTINGS: &str = "activity-settings.json";
pub const THRESHOLDS: [u32; 6] = [0, 5, 10, 15, 30, 60];

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    pub enabled: bool,
    pub focus_apps: BTreeSet<String>,
    pub threshold_seconds: u32,
    pub group_interruptions: bool,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            enabled: true,
            focus_apps: BTreeSet::new(),
            threshold_seconds: 5,
            group_interruptions: true,
        }
    }
}

impl Rules {
    pub fn load(history: &Path) -> Self {
        match fs::read(history.with_file_name(SETTINGS)) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|_| Self {
                enabled: false,
                ..Self::default()
            }),
            Err(e) => Self {
                enabled: e.kind() == io::ErrorKind::NotFound,
                ..Self::default()
            },
        }
    }

    pub fn save(&self, history: &Path) -> io::Result<()> {
        write_json(&history.with_file_name(SETTINGS), self)
    }
}

// Replace a complete file only after the new data has been written successfully.
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_bytes(path, &serde_json::to_vec(value)?)
}

pub(crate) fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&temp)?;
    let written = file.write_all(bytes);
    drop(file);
    let result = written.and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

#[derive(Serialize, Deserialize)]
pub struct Record {
    pub rules: Rules,
    pub visits: Vec<Visit>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Visit {
    pub app: String,
    pub start_ms: u32,
    pub end_ms: u32,
}

impl Visit {
    pub fn duration(&self) -> u32 {
        self.end_ms - self.start_ms
    }
}

#[derive(Default)]
pub struct Recorder {
    visits: Vec<Visit>,
    current: Option<String>,
    since: u32,
}

impl Recorder {
    pub fn change(&mut self, ms: u32, app: Option<String>) {
        if ms < self.since || app == self.current {
            return;
        }
        if let Some(previous) = self.current.take()
            && ms > self.since
        {
            self.visits.push(Visit {
                app: previous,
                start_ms: self.since,
                end_ms: ms,
            });
        }
        self.current = app;
        self.since = ms;
    }

    pub fn finish(mut self, duration_ms: u32) -> Vec<Visit> {
        self.change(duration_ms, None);
        self.visits
    }
}

impl Session {
    pub fn duration_ms(&self) -> u32 {
        u32::from(self.minutes) * 60_000
    }

    pub fn activity_path(&self, history: &Path) -> PathBuf {
        history
            .with_file_name("activity")
            .join(format!("{}.json", self.start.unix_timestamp_nanos()))
    }

    pub fn save_activity(&self, history: &Path, record: &Record) -> io::Result<()> {
        write_json(&self.activity_path(history), record)
    }

    pub fn load_activity(&self, history: &Path) -> io::Result<Record> {
        let record: Record = serde_json::from_slice(&fs::read(self.activity_path(history))?)?;
        let mut end = 0;
        for visit in &record.visits {
            if visit.start_ms < end
                || visit.end_ms <= visit.start_ms
                || visit.end_ms > self.duration_ms()
                || visit.app.is_empty()
            {
                return Err(io::ErrorKind::InvalidData.into());
            }
            end = visit.end_ms;
        }
        Ok(record)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Focus,
    Brief,
    Interruption,
}

pub struct Usage {
    pub app: String,
    pub time_ms: u32,
    pub visits: usize,
    pub focused: bool,
    pub interrupted_ms: u32,
}

#[derive(Default)]
pub struct Summary {
    pub apps: Vec<Usage>,
    pub kinds: Vec<Kind>,
    pub switches: usize,
    pub interruptions: usize,
    pub distracted_ms: u32,
    pub longest_ms: u32,
}

impl Summary {
    pub fn calculate(visits: &[Visit], rules: &Rules) -> Self {
        let mut result = Self::default();
        let mut apps = BTreeMap::new();
        for (i, visit) in visits.iter().enumerate() {
            let focused = if rules.focus_apps.is_empty() {
                visit.app == visits[0].app
            } else {
                rules.focus_apps.contains(&visit.app)
            };
            let usage = apps.entry(&visit.app).or_insert_with(|| Usage {
                app: visit.app.clone(),
                time_ms: 0,
                visits: 0,
                focused,
                interrupted_ms: 0,
            });
            usage.time_ms += visit.duration();
            usage.visits += 1;
            if i > 0 && visits[i - 1].app != visit.app {
                result.switches += 1;
            }
            result
                .kinds
                .push(if focused { Kind::Focus } else { Kind::Brief });
        }
        // An uninterrupted detour can span several apps. Apply the grace period
        // to the whole detour, not each individual visit inside it.
        let mut streak = 0;
        let mut i = 0;
        while i < visits.len() {
            if i > 0 && visits[i - 1].end_ms != visits[i].start_ms {
                streak = 0;
            }
            if result.kinds[i] == Kind::Focus {
                streak += visits[i].duration();
                result.longest_ms = result.longest_ms.max(streak);
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while rules.group_interruptions
                && i < visits.len()
                && result.kinds[i] != Kind::Focus
                && visits[i - 1].end_ms == visits[i].start_ms
            {
                i += 1;
            }
            let away = visits[i - 1].end_ms - visits[start].start_ms;
            if away > rules.threshold_seconds.saturating_mul(1000) {
                result.kinds[start..i].fill(Kind::Interruption);
                for visit in &visits[start..i] {
                    if let Some(app) = apps.get_mut(&visit.app) {
                        app.interrupted_ms += visit.duration();
                    }
                }
                result.interruptions += 1;
                result.distracted_ms += away;
                streak = 0;
            }
        }
        result.apps = apps.into_values().collect();
        result
            .apps
            .sort_by_key(|app| std::cmp::Reverse(app.time_ms));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_visits_separately_from_continuous_interruptions() {
        let mut recorder = Recorder::default();
        for (ms, app) in [
            (0, "zed"),
            (4000, "zed"),
            (10000, "msedge"),
            (15000, "zed"),
            (20000, "teams"),
            (23000, "outlook"),
            (26000, "zed"),
            (32000, "teams"),
        ] {
            recorder.change(ms, Some(app.into()));
        }
        let visits = recorder.finish(41000);
        let mut rules = Rules::default();
        let summary = Summary::calculate(&visits, &rules);
        assert_eq!((summary.switches, summary.interruptions), (6, 2));
        assert_eq!((summary.distracted_ms, summary.longest_ms), (15000, 15000));
        let zed = &summary.apps[0];
        assert_eq!(zed.app, "zed");
        assert_eq!((zed.visits, zed.time_ms), (3, 21000));
        assert_eq!(summary.apps[1].interrupted_ms, 12000);
        rules.group_interruptions = false;
        assert_eq!(Summary::calculate(&visits, &rules).interruptions, 1);
        rules.threshold_seconds = 2;
        rules.focus_apps = BTreeSet::from(["zed".into(), "msedge".into()]);
        let summary = Summary::calculate(&visits, &rules);
        assert_eq!((summary.interruptions, summary.longest_ms), (3, 20000));
    }

    #[test]
    fn unobserved_time_does_not_inflate_streaks_or_merge_detours() {
        let mut recorder = Recorder::default();
        for (ms, app) in [
            (1000, Some("zed")),
            (6000, None),
            (16000, Some("zed")),
            (20000, Some("teams")),
            (24000, None),
            (64000, Some("teams")),
        ] {
            recorder.change(ms, app.map(str::to_string));
        }
        let visits = recorder.finish(68000);
        let summary = Summary::calculate(&visits, &Rules::default());
        assert_eq!(summary.longest_ms, 5000);
        assert_eq!((summary.switches, summary.interruptions), (1, 0));
        assert_eq!(visits.iter().map(Visit::duration).sum::<u32>(), 17000);
    }
}
