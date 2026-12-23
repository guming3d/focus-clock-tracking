use super::*;
use std::{fs, time::Instant};
use windows_sys::Win32::System::{ProcessStatus::*, Threading::*};

#[test]
fn native_session_flow() {
    let directory = std::env::temp_dir().join(format!("focus-window-{}", std::process::id()));
    assert!(!directory.exists());
    let path = directory.join("sessions.csv");
    let window = Window::create(path.clone(), None).unwrap();
    unsafe {
        let icon = LoadIconW(GetModuleHandleW(null()), APP_ICON);
        assert!(!icon.is_null(), "missing embedded application icon");
        assert_eq!(GetClassLongPtrW(window.hwnd, GCLP_HICON), icon as usize);
        assert_ne!(GetClassLongPtrW(window.hwnd, GCLP_HICONSM), 0);
    }
    let click = |id| unsafe {
        SendMessageW(GetDlgItem(window.hwnd, id), BM_CLICK, 0, 0);
    };
    let visible = |id| unsafe {
        GetWindowLongW(GetDlgItem(window.hwnd, id), GWL_STYLE) as u32 & WS_VISIBLE != 0
    };
    assert!(visible(SOUND) && !visible(SOUND_CHOICE) && !visible(PREVIEW));
    click(SOUND);
    assert!(visible(SOUND_CHOICE) && visible(PREVIEW));
    let alarm = sound::Sound::choices()
        .into_iter()
        .find(|s| s.event() == Some("Notification.Looping.Alarm2"))
        .unwrap();
    window.select_sound(alarm);
    assert_eq!(
        sound::Sound::load(&path).event(),
        Some("Notification.Looping.Alarm2")
    );
    assert!(!path.exists());
    click(PRESET);
    click(ACTION);
    assert!(!visible(SOUND_CHOICE) && !visible(PREVIEW));
    assert!(window.model.borrow().clock.running());
    assert_eq!(
        unsafe { IsWindowEnabled(GetDlgItem(window.hwnd, PRESET + 1)) },
        0
    );
    monitor::simulate(100, "outlook");
    click(ACTION);
    assert!(!path.exists());
    assert!(!directory.join("activity").exists());
    assert!(monitor::stop().is_none());
    click(ACTION);
    for (ms, app) in [
        (0, "zed"),
        (120000, "msedge"),
        (180000, "zed"),
        (300000, "ms-teams"),
        (315000, "outlook"),
        (345000, "zed"),
        (600100, "outlook"),
    ] {
        monitor::simulate(ms, app);
    }
    click(HISTORY);
    assert!(window.model.borrow().history);
    assert!(!visible(SOUND));
    let deadline = ticks() + 600_000;
    assert_eq!(window.update_at(None, deadline), Some(10));
    assert_eq!(window.update_at(None, deadline + 1), None);
    assert!(monitor::stop().is_none());
    assert!(visible(SESSION) && !visible(SESSION + 1));
    click(SESSION);
    assert!(visible(BACK) && visible(TIMELINE) && !visible(DAY));
    let (activity_path, session_date) = {
        let model = window.model.borrow();
        let details = model.details.as_ref().unwrap();
        assert_eq!(details.record.visits.last().unwrap().end_ms, 600000);
        assert_eq!(details.summary.switches, 5);
        assert_eq!(details.summary.interruptions, 2);
        assert_eq!(details.summary.apps[0].visits, 3);
        (
            details.session.activity_path(&path),
            details.session.end.date(),
        )
    };
    click(TIMELINE);
    assert!(visible(OLDER));
    click(OLDER);
    assert_eq!(window.model.borrow().pages(), (1, 2));
    click(BY_APP);
    assert_eq!(window.model.borrow().pages(), (0, 1));
    click(BACK);
    assert!(visible(SESSION) && visible(DAY));
    for id in [DAY, WEEK, MONTH] {
        click(id);
        let model = window.model.borrow();
        assert!(model.selected(id));
        assert_eq!((model.report.total(), model.report.minutes), (1, 10));
    }
    click(PREVIOUS);
    assert_eq!(window.model.borrow().report.total(), 0);
    click(NEXT);
    assert_eq!(window.model.borrow().report.total(), 1);
    click(FOCUS);
    assert!(window.model.borrow().clock.complete());
    let preferences = Rules {
        enabled: false,
        focus_apps: ["zed".into(), "msedge".into()].into(),
        ..Rules::default()
    };
    preferences.save(&path).unwrap();
    window.model.borrow_mut().rules = Rules::load(&path);
    click(HISTORY);
    window.model.borrow_mut().date = session_date;
    click(DAY);
    click(SESSION);
    {
        let mut model = window.model.borrow_mut();
        let details = model.details.as_mut().unwrap();
        assert_eq!(details.summary.interruptions, 2);
        let mut rules = details.record.rules.clone();
        rules.focus_apps = preferences.focus_apps.clone();
        details.update_rules(&path, rules).unwrap();
    }
    click(BACK);
    click(SESSION);
    {
        let model = window.model.borrow();
        let details = model.details.as_ref().unwrap();
        assert_eq!(details.summary.interruptions, 1);
        assert_eq!(details.summary.distracted_ms, 45000);
    }
    click(FOCUS);
    click(PRESET + 1);
    click(ACTION);
    assert!(monitor::stop().is_none());
    click(HISTORY);
    assert_eq!(window.update_at(None, ticks() + 900_000), Some(15));
    assert_eq!(fs::read_dir(directory.join("activity")).unwrap().count(), 1);
    assert!(window.model.borrow().has_activity.contains(&false));
    assert!(!visible(SESSION));
    unsafe { DestroyWindow(window.hwnd) };
    fs::remove_file(activity_path).unwrap();
    fs::remove_dir(directory.join("activity")).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_file(directory.join("activity-settings.json")).unwrap();
    fs::remove_file(directory.join(sound::PREFERENCE)).unwrap();
    fs::remove_dir(directory).unwrap();
}

#[test]
#[ignore = "Run separately with --release --ignored --nocapture for resource measurements"]
fn native_resource_sample() {
    fn cpu_ticks() -> u64 {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        assert_ne!(
            unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) },
            0
        );
        let value = |t: &FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        value(kernel) + value(user)
    }

    let window = Window::create(std::env::temp_dir().join("focus-unused.csv"), None).unwrap();
    for (case, command) in [("idle", None), ("countdown", Some(ACTION))] {
        window.update(command);
        let start = Instant::now();
        let cpu = cpu_ticks();
        let mut wakeups = 0;
        unsafe {
            while start.elapsed().as_millis() < 5_000 {
                let remaining = 5_000u32.saturating_sub(start.elapsed().as_millis() as u32);
                if MsgWaitForMultipleObjectsEx(
                    0,
                    null(),
                    remaining,
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                ) == WAIT_TIMEOUT
                {
                    break;
                }
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    if msg.message == WM_TIMER && msg.wParam == TIMER {
                        wakeups += 1;
                    }
                    DispatchMessageW(&msg);
                }
            }
            let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
            let size = size_of_val(&mem) as u32;
            assert_ne!(
                K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut mem).cast(), size),
                0
            );
            println!(
                "{case}: {:.1}s, {:.2} ms CPU, {:.2} MiB working set, {:.2} MiB private commit, {wakeups} timer messages",
                start.elapsed().as_secs_f64(),
                (cpu_ticks() - cpu) as f64 / 10_000.0,
                mem.WorkingSetSize as f64 / 1048576.0,
                mem.PrivateUsage as f64 / 1048576.0,
            );
        }
    }
    unsafe { DestroyWindow(window.hwnd) };
}
