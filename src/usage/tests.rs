use super::*;
use std::path::PathBuf;
use time::format_description::well_known::Rfc3339;

fn time(s: &str) -> OffsetDateTime {
    OffsetDateTime::parse(s, &Rfc3339).unwrap()
}

fn history(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("focus-usage-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    root.join("sessions.csv")
}

fn cleanup(path: &Path) {
    let directory = path.with_file_name("usage");
    for entry in fs::read_dir(&directory).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(directory).unwrap();
    fs::remove_dir(path.parent().unwrap()).unwrap();
}

fn app(name: &str) -> Change {
    Change::Foreground(Some(name.into()))
}

#[test]
fn visits_survive_checkpoints_pauses_and_restarts_without_counting_gaps() {
    let path = history("visits");
    let start = time("2026-12-21T08:00:00+08:00");
    let at = |minute| start + Duration::minutes(minute);
    let mut log = Log::open(&path, start).unwrap();
    log.change(start, app("zed"));
    log.flush(at(1)).unwrap();
    log.change(at(2), app("zed"));
    log.change(at(25), app("msedge"));
    log.change(at(33), Change::Pause);
    log.flush(at(45)).unwrap();
    log.change(at(60), app("teams"));
    log.change(at(92), app("zed"));
    log.flush(at(93)).unwrap();
    drop(log);
    let mut log = Log::open(&path, at(120)).unwrap();
    log.change(at(120), app("zed"));
    log.flush(at(122)).unwrap();
    let report = Report::load(&path, Period::Day, start.date()).unwrap();
    assert_eq!(report.days[0], 68 * 60_000);
    assert_eq!(report.switches, 2);
    assert_eq!(report.visits.len(), 5);
    assert_eq!(report.visits[0].duration(), 25 * 60_000);
    assert_eq!(report.visits[2].start_ms, 9 * 3_600_000);
    assert_eq!(report.apps[0].app, "teams");
    assert_eq!((report.apps[1].visits, report.apps[1].ms), (3, 28 * 60_000));
    cleanup(&path);
}

#[test]
fn midnight_splits_a_visit_across_local_day_week_and_month() {
    let path = history("midnight");
    let start = time("2026-05-31T23:55:00+08:00");
    let end = start + Duration::minutes(20);
    let mut log = Log::open(&path, start).unwrap();
    log.change(start, app("winword"));
    log.change(end - Duration::minutes(2), app("msedge"));
    log.flush(end).unwrap();
    let sun = Report::load(&path, Period::Day, start.date()).unwrap();
    assert_eq!(sun.visits[0].end_ms, 86_400_000);
    let mon = Report::load(&path, Period::Day, end.date()).unwrap();
    assert_eq!(mon.visits[0].start_ms, 0);
    assert_eq!(mon.visits[0].duration(), 13 * 60_000);
    for period in [Period::Week, Period::Month] {
        let may = Report::load(&path, period, start.date()).unwrap();
        let june = Report::load(&path, period, end.date()).unwrap();
        assert_eq!(may.days.iter().sum::<u64>(), 5 * 60_000);
        assert_eq!(june.days[0], 15 * 60_000);
        assert_eq!(june.switches, 1);
        assert_eq!(june.apps.len(), 2);
    }
    cleanup(&path);
}

#[test]
fn retention_compacts_timelines_then_expires_totals_without_touching_focus_history() {
    let path = history("retention");
    let start = time("2025-03-22T09:00:00Z");
    let day = |n| (start + Duration::days(n)).date();
    let mut log = Log::open(&path, start).unwrap();
    log.change(start, app("outlook"));
    log.flush(start + Duration::minutes(10)).unwrap();
    drop(log);
    let directory = path.with_file_name("usage");
    let temp = directory.join("2025-03-22.123.tmp");
    let unrelated = directory.join("notes.json");
    fs::File::create_new(&temp).unwrap();
    fs::File::create_new(&unrelated).unwrap();
    let load = || Report::load(&path, Period::Day, day(0)).unwrap();
    Log::maintain(&path, day(89)).unwrap();
    assert!(!temp.exists());
    assert_eq!(load().visits.len(), 1);
    Log::maintain(&path, day(90)).unwrap();
    assert!(load().visits.is_empty());
    assert_eq!(load().apps[0].ms, 600_000);
    Log::maintain(&path, day(365)).unwrap();
    assert!(load().apps.is_empty());
    assert!(unrelated.exists());
    assert!(!path.exists());
    cleanup(&path);
}

#[test]
fn frequent_switching_stays_compact_and_shortens_oldest_timeline_first() {
    let path = history("cap");
    let start = time("2026-04-01T09:00:00Z");
    let mut log = Log::open(&path, start).unwrap();
    let mut sizes = Vec::new();
    for day in 0..2 {
        let at = start + Duration::days(day);
        for i in 0..1000 {
            let name = if i % 2 == 0 { "msedge" } else { "zed" };
            log.change(at + Duration::seconds(i * 25), app(name));
        }
        let end = at + Duration::seconds(25_000);
        log.change(end, Change::Pause);
        log.flush(end).unwrap();
        let bytes = fs::metadata(
            path.with_file_name("usage")
                .join(format!("{}.json", at.date())),
        )
        .unwrap()
        .len();
        sizes.push(bytes);
        if day == 0 {
            assert!(bytes < 26_000);
            log.store.budget = 2 * bytes.next_multiple_of(4096) + 4096;
        }
    }
    println!("1,000 foreground visits: {} bytes", sizes[0]);
    let first = Report::load(&path, Period::Day, start.date()).unwrap();
    let next = Report::load(&path, Period::Day, (start + Duration::DAY).date()).unwrap();
    assert_eq!(first.switches, 999);
    assert!(first.visits.is_empty());
    assert_eq!(next.visits.len(), 1000);
    let month = Report::load(&path, Period::Month, start.date()).unwrap();
    assert_eq!((month.apps[0].visits, month.switches), (1000, 1998));
    cleanup(&path);
}
