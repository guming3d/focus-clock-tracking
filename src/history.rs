use csv::StringRecord;
use std::{
    fs::{self, File, OpenOptions},
    io,
    path::Path,
};
use time::{Date, Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::clock::PRESETS;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    pub minutes: u8,
    pub topic: Option<String>,
}

impl Session {
    pub fn append(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let timestamp = |t: OffsetDateTime| t.format(&Rfc3339).map_err(io::Error::other);
        let mut row = StringRecord::new();
        row.push_field(&timestamp(self.start)?);
        row.push_field(&timestamp(self.end)?);
        row.push_field(&self.minutes.to_string());
        if let Some(topic) = &self.topic {
            row.push_field(topic);
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let mut writer = csv::Writer::from_writer(file);
        writer.write_record(&row)?;
        writer.flush()
    }

    fn parse(row: &StringRecord) -> Option<Self> {
        let mut fields = row.iter();
        let start = OffsetDateTime::parse(fields.next()?, &Rfc3339).ok()?;
        let end = OffsetDateTime::parse(fields.next()?, &Rfc3339).ok()?;
        let minutes = fields.next()?.parse().ok()?;
        let topic = fields.next().map(str::trim).filter(|s| !s.is_empty());
        (fields.next().is_none()
            && PRESETS.contains(&minutes)
            && end - start == Duration::minutes(minutes.into()))
        .then_some(Self {
            start,
            end,
            minutes,
            topic: topic.map(str::to_owned),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Day,
    Week,
    Month,
}

impl Period {
    pub fn start(self, date: Date) -> Date {
        match self {
            Self::Day => date,
            Self::Week => date - Duration::days(date.weekday().number_days_from_monday().into()),
            Self::Month => date.replace_day(1).unwrap(),
        }
    }

    pub fn length(self, date: Date) -> u8 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => date.month().length(date.year()),
        }
    }

    pub fn step(self, date: Date, forward: bool) -> Date {
        let start = self.start(date);
        if forward {
            start + Duration::days(self.length(start).into())
        } else {
            self.start(start - Duration::DAY)
        }
    }
}

#[derive(Default)]
pub struct Report {
    pub counts: [u32; 31],
    pub minutes: u32,
    pub entries: Vec<Session>,
    pub skipped: bool,
}

impl Report {
    pub fn load(path: &Path, period: Period, date: Date) -> io::Result<Self> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let start = period.start(date);
        let mut report = Self::default();
        // Older and untitled sessions have three fields; named sessions have four.
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_reader(file);
        let mut row = StringRecord::new();
        while reader.read_record(&mut row)? {
            if let Some(session) = Session::parse(&row) {
                let day = (session.end.date() - start).whole_days();
                if (0..i64::from(period.length(start))).contains(&day) {
                    report.counts[day as usize] += 1;
                    report.minutes += u32::from(session.minutes);
                    if period == Period::Day {
                        report.entries.push(session);
                    }
                }
            } else {
                report.skipped = true;
            }
        }
        report
            .entries
            .sort_unstable_by_key(|s| std::cmp::Reverse(s.end));
        Ok(report)
    }

    pub fn total(&self) -> u32 {
        self.counts.iter().sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn parse(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &Rfc3339).unwrap()
    }

    #[test]
    fn calendar_navigation_crosses_leap_month_and_year_boundaries() {
        let date = parse("2024-03-31T09:00:00Z").date();
        let february = Period::Month.step(date, false);
        assert_eq!(Period::Month.length(february), 29);
        assert_eq!(
            Period::Month.step(february, true),
            Period::Month.start(date)
        );
        let new_year = parse("2025-01-01T00:00:00Z").date();
        assert_eq!(Period::Week.start(new_year).to_string(), "2024-12-30");
        assert_eq!(Period::Week.step(new_year, true).to_string(), "2025-01-06");
    }

    #[test]
    fn history_survives_reopening_and_groups_by_local_finish_date() {
        let path = std::env::temp_dir().join(format!("focus-history-{}.csv", std::process::id()));
        let mut file = File::create_new(&path).unwrap();
        writeln!(file, "incomplete record").unwrap();
        drop(file);
        for (end, minutes) in [
            ("2026-05-31T23:55:00+08:00", 15),
            ("2026-06-01T00:10:00+08:00", 10),
            ("2026-06-02T12:30:00+08:00", 25),
            ("2026-06-08T09:30:00+08:00", 20),
        ] {
            let end = parse(end);
            Session {
                start: end - Duration::minutes(minutes.into()),
                end,
                minutes,
                topic: None,
            }
            .append(&path)
            .unwrap();
        }
        let date = parse("2026-06-01T00:00:00+08:00").date();
        let day = Report::load(&path, Period::Day, date).unwrap();
        let week = Report::load(&path, Period::Week, date).unwrap();
        let month = Report::load(&path, Period::Month, date).unwrap();
        fs::remove_file(path).unwrap();
        assert!(day.skipped);
        assert_eq!((day.entries.len(), day.minutes), (1, 10));
        assert_eq!(&week.counts[..7], &[1, 1, 0, 0, 0, 0, 0]);
        assert_eq!((month.total(), month.minutes), (3, 55));
    }

    #[test]
    fn topics_round_trip_alongside_legacy_and_untitled_sessions() {
        let path = std::env::temp_dir().join(format!("focus-topics-{}.csv", std::process::id()));
        let mut file = File::create_new(&path).unwrap();
        writeln!(file, "2026-06-01T08:00:00Z,2026-06-01T08:10:00Z,10").unwrap();
        drop(file);
        let mut session = Session {
            start: parse("2026-06-01T09:00:00Z"),
            end: parse("2026-06-01T09:25:00Z"),
            minutes: 25,
            topic: Some("设计评审, \"Focus\" & notes".into()),
        };
        session.append(&path).unwrap();
        session.start += Duration::HOUR;
        session.end += Duration::HOUR;
        let topic = session.topic.take();
        session.append(&path).unwrap();
        let report = Report::load(&path, Period::Day, session.end.date()).unwrap();
        fs::remove_file(path).unwrap();
        assert!(!report.skipped);
        assert_eq!((report.total(), report.minutes), (3, 60));
        assert_eq!(report.entries[0].topic, None);
        assert_eq!(report.entries[1].topic, topic);
        assert_eq!(report.entries[2].topic, None);
    }
}
