use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::Path,
};
use time::{Date, Duration, OffsetDateTime, format_description::well_known::Rfc3339};

use crate::clock::PRESETS;

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub start: OffsetDateTime,
    pub end: OffsetDateTime,
    pub minutes: u8,
}

impl Session {
    pub fn append(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let timestamp = |t: OffsetDateTime| t.format(&Rfc3339).map_err(io::Error::other);
        let row = format!(
            "{},{},{}\n",
            timestamp(self.start)?,
            timestamp(self.end)?,
            self.minutes
        );
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(row.as_bytes())
    }

    fn parse(row: &str) -> Option<Self> {
        let mut fields = row.split(',');
        let start = OffsetDateTime::parse(fields.next()?, &Rfc3339).ok()?;
        let end = OffsetDateTime::parse(fields.next()?, &Rfc3339).ok()?;
        let minutes = fields.next()?.parse().ok()?;
        (fields.next().is_none()
            && PRESETS.contains(&minutes)
            && end - start == Duration::minutes(minutes.into()))
        .then_some(Self {
            start,
            end,
            minutes,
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
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        while reader.read_line(&mut line)? != 0 {
            if let Some(session) = Session::parse(line.trim_end()) {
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
            line.clear();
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
}
