use super::*;
use std::{fs, sync::Mutex, time::Instant};
use windows_sys::Win32::System::{ProcessStatus::*, Threading::*};

// Each native test owns the desktop foreground listener and the clock's window class.
static NATIVE_WINDOW: Mutex<()> = Mutex::new(());

#[test]
fn native_usage_reports_and_focus_sessions_work_independently() {
    let _guard = NATIVE_WINDOW.lock().unwrap();
    let root = std::env::temp_dir().join(format!("focus-all-day-{}", std::process::id()));
    let path = root.join("sessions.csv");
    assert!(!root.exists());
    let instance = background::instance(&path).unwrap();
    assert!(background::instance(&path).is_err());
    let window = Window::create(path.clone(), None).unwrap();
    let click = |id| unsafe {
        SendMessageW(GetDlgItem(window.hwnd, id), BM_CLICK, 0, 0);
    };
    window.initialize_background();
    click(USAGE);
    assert!(window.model.borrow().visible(ENABLE_USAGE));
    assert!(!root.join("usage").exists());
    assert!(!window.model.borrow().settings.background);

    let start = local_now()
        .date()
        .midnight()
        .assume_offset(local_now().offset());
    let mut log = usage::Log::open(&path, start).unwrap();
    for (i, app) in ["zed", "msedge", "zed", "ms-teams", "zed"]
        .iter()
        .enumerate()
    {
        log.change(
            start + time::Duration::minutes(i as i64),
            usage::Change::Foreground(Some((*app).into())),
        );
    }
    log.change(start + time::Duration::minutes(5), usage::Change::Pause);
    log.flush(start + time::Duration::minutes(5)).unwrap();
    click(USAGE);
    assert_eq!(window.model.borrow().usage.switches, 4);
    click(TIMELINE);
    assert!(window.model.borrow().selected(TIMELINE));
    assert!(window.model.borrow().visible(OLDER));
    click(OLDER);
    assert_eq!(window.model.borrow().pages(), (1, 2));
    click(PREVIOUS);
    assert!(window.model.borrow().usage.apps.is_empty());
    click(NEXT);
    for id in [DAY, WEEK, MONTH] {
        click(id);
        let model = window.model.borrow();
        assert_eq!(model.usage.apps[0].ms, 180_000);
        assert_eq!(model.usage.apps[0].visits, 3);
        assert_eq!(model.visible(TIMELINE), id == DAY);
    }
    let click_chart = |fraction: f64| {
        let chart = scaled_rect(
            window.model.borrow().usage_chart().unwrap(),
            window.dpi.get(),
        );
        let x = chart.left + (f64::from(chart.right - chart.left) * fraction) as i32;
        let y = (chart.top + chart.bottom) / 2;
        unsafe { SendMessageW(window.hwnd, WM_LBUTTONDOWN, 0, (x | (y << 16)) as isize) };
    };
    click_chart((f64::from(start.day()) - 0.5) / f64::from(Period::Month.length(start.date())));
    assert!(window.model.borrow().selected(DAY));
    assert_eq!(window.model.borrow().date, start.date());
    click_chart(0.9);
    assert!(window.model.borrow().selected(TIMELINE));
    assert_eq!(window.model.borrow().pages(), (1, 2));
    click(HISTORY);
    assert!(window.model.borrow().report.entries.is_empty());
    click(FOCUS);
    assert!(monitor::start_usage(window.hwnd, log));
    window.model.borrow_mut().settings.tracking = Tracking::On;
    click(ACTION);
    monitor::simulate_usage("outlook");
    std::thread::sleep(std::time::Duration::from_millis(32));
    click(ACTION);
    assert!(!path.exists());
    window.pause(monitor::LOCKED, true);
    window.pause(monitor::ASLEEP, true);
    window.pause(monitor::ASLEEP, false);
    monitor::simulate_usage("ignored");
    std::thread::sleep(std::time::Duration::from_millis(32));
    window.pause(monitor::LOCKED, false);
    monitor::simulate_usage("winword");
    std::thread::sleep(std::time::Duration::from_millis(32));
    click(ACTION);
    window.set_tracking(Tracking::Paused);
    assert!(usage::Settings::load(&path).tracking == Tracking::Paused);
    monitor::simulate(50, "zed");
    click(ACTION);
    click(USAGE);
    {
        let model = window.model.borrow();
        let apps = &model.usage.apps;
        assert!(apps.iter().any(|a| a.app == "outlook"));
        assert!(apps.iter().any(|a| a.app == "winword"));
        assert!(!apps.iter().any(|a| a.app == "ignored"));
    }
    window.set_tracking(Tracking::Off);
    unsafe { SendMessageW(window.hwnd, WM_CLOSE, 0, 0) };
    assert_eq!(unsafe { IsWindow(window.hwnd) }, 0);
    drop(instance);
    fs::remove_file(root.join("instance.lock")).unwrap();
    fs::remove_file(root.join("usage-settings.json")).unwrap();
    fs::remove_file(root.join("usage").join(format!("{}.json", start.date()))).unwrap();
    fs::remove_dir(root.join("usage")).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
#[ignore = "Requires a Windows shell with a notification area"]
fn native_tray_registration() {
    let _guard = NATIVE_WINDOW.lock().unwrap();
    let path = std::env::temp_dir()
        .join(format!("focus-icon-{}", std::process::id()))
        .join("sessions.csv");
    assert!(!path.parent().unwrap().exists());
    let window = Window::create(path.clone(), None).unwrap();
    let registration = tray::show(window.hwnd, Tracking::Off, false);
    if registration.is_ok() {
        window.tray_available.set(true);
        window.set_background(true);
        assert!(usage::Settings::load(&path).background);
        window.set_background(false);
        assert!(!usage::Settings::load(&path).background);
        fs::remove_file(path.with_file_name("usage-settings.json")).unwrap();
        fs::remove_dir(path.parent().unwrap()).unwrap();
    }
    unsafe { DestroyWindow(window.hwnd) };
    registration.unwrap();
}

#[test]
fn native_background_close_keeps_timer_running_until_exit() {
    let _guard = NATIVE_WINDOW.lock().unwrap();
    let root = std::env::temp_dir().join(format!("focus-tray-{}", std::process::id()));
    assert!(!root.exists());
    let path = root.join("sessions.csv");
    let window = Window::create(path.clone(), None).unwrap();
    window.model.borrow_mut().settings.background = true;
    window.tray_available.set(true);
    window.update(Some(ACTION));
    unsafe { SendMessageW(window.hwnd, WM_CLOSE, 0, 0) };
    assert_ne!(unsafe { IsWindow(window.hwnd) }, 0);
    assert_eq!(unsafe { IsWindowVisible(window.hwnd) }, 0);
    assert!(window.model.borrow().clock.running());
    assert_eq!(window.update_at(None, ticks() + 25 * 60_000), Some(25));
    assert!(path.exists());
    window.tray_available.set(false);
    unsafe { SendMessageW(window.hwnd, WM_CLOSE, 0, 0) };
    assert_ne!(unsafe { IsIconic(window.hwnd) }, 0);
    window.exit();
    assert_eq!(unsafe { IsWindow(window.hwnd) }, 0);
    for entry in fs::read_dir(root.join("activity")).unwrap() {
        fs::remove_file(entry.unwrap().path()).unwrap();
    }
    fs::remove_dir(root.join("activity")).unwrap();
    fs::remove_file(path).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn daily_topics_follow_sessions_across_pages() {
    let path = std::env::temp_dir().join(format!("focus-pages-{}.csv", std::process::id()));
    assert!(!path.exists());
    let mut model = Model::new(path.clone());
    let mut start = OffsetDateTime::UNIX_EPOCH;
    for topic in [
        Some("Planning"),
        Some("Design review"),
        None,
        Some("Reading"),
        None,
    ] {
        let end = start + time::Duration::minutes(25);
        crate::history::Session {
            start,
            end,
            minutes: 25,
            topic: topic.map(str::to_owned),
        }
        .append(&path)
        .unwrap();
        start = end;
    }
    model.view = View::History;
    model.date = start.date();
    model.reload();
    fs::remove_file(path).unwrap();
    assert!(!model.visible(DAY_TOPIC));
    assert_eq!(model.day_topic(DAY_TOPIC + 1), Some("Reading"));
    model.command(OLDER, 0, "");
    assert_eq!(model.day_topic(DAY_TOPIC), Some("Planning"));
    assert!(!model.visible(DAY_TOPIC + 1));
    model.command(NEWER, 0, "");
    assert!(!model.visible(DAY_TOPIC));
}

#[test]
fn native_session_flow() {
    let _guard = NATIVE_WINDOW.lock().unwrap();
    let directory = std::env::temp_dir().join(format!("focus-window-{}", std::process::id()));
    assert!(!directory.exists());
    let path = directory.join("sessions.csv");
    let window = Window::create(path.clone(), None).unwrap();
    unsafe {
        let icon = GetClassLongPtrW(window.hwnd, GCLP_HICON) as HICON;
        let mut info = ICONINFOEXW {
            cbSize: size_of::<ICONINFOEXW>() as u32,
            ..Default::default()
        };
        assert_ne!(GetIconInfoExW(icon, &mut info), 0);
        DeleteObject(info.hbmMask);
        DeleteObject(info.hbmColor);
        assert_eq!(info.wResID as usize, APP_ICON as usize);
        assert_eq!(
            GetClassLongPtrW(window.hwnd, GCLP_HMODULE),
            GetModuleHandleW(null()) as usize
        );
        assert_ne!(GetClassLongPtrW(window.hwnd, GCLP_HICONSM), 0);
    }
    let click = |id| unsafe {
        SendMessageW(GetDlgItem(window.hwnd, id), BM_CLICK, 0, 0);
    };
    let visible = |id| unsafe {
        GetWindowLongW(GetDlgItem(window.hwnd, id), GWL_STYLE) as u32 & WS_VISIBLE != 0
    };
    let topic = unsafe { GetDlgItem(window.hwnd, TOPIC) };
    let enter_topic = |text: &str| unsafe {
        assert_ne!(SetWindowTextW(topic, wide(text).as_ptr()), 0);
    };
    assert!(visible(TOPIC_LABEL) && visible(TOPIC));
    enter_topic("Planning");
    click(HISTORY);
    assert!(!visible(TOPIC) && !visible(TOPIC_LABEL));
    click(FOCUS);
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
    assert_eq!(window.control_text(TOPIC), "Planning");
    click(ACTION);
    assert!(!visible(SOUND_CHOICE) && !visible(PREVIEW));
    assert!(window.model.borrow().clock.running());
    assert!(!visible(TOPIC) && !visible(TOPIC_LABEL));
    assert_eq!(window.model.borrow().clock.topic(), Some("Planning"));
    assert_eq!(
        unsafe { IsWindowEnabled(GetDlgItem(window.hwnd, PRESET + 1)) },
        0
    );
    monitor::simulate(100, "outlook");
    click(ACTION);
    assert!(!path.exists());
    assert!(!directory.join("activity").exists());
    assert!(monitor::stop().is_none());
    assert!(visible(TOPIC) && window.control_text(TOPIC).is_empty());
    let review = "评审, \"Focus\" & notes";
    enter_topic(&format!("  {review}  "));
    window.activate(topic);
    assert_eq!(window.model.borrow().clock.topic(), Some(review));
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
    assert!(window.model.borrow().view == View::History);
    assert!(!visible(SOUND));
    let deadline = ticks() + 600_000;
    assert_eq!(window.update_at(None, deadline), Some(10));
    assert_eq!(window.update_at(None, deadline + 1), None);
    assert!(monitor::stop().is_none());
    assert!(visible(SESSION) && !visible(SESSION + 1));
    assert!(visible(DAY_TOPIC) && !visible(DAY_TOPIC + 1));
    assert_eq!(window.control_text(DAY_TOPIC), review);
    click(SESSION);
    assert!(visible(BACK) && visible(TIMELINE) && !visible(DAY));
    assert!(!visible(DAY_TOPIC));
    let (activity_path, session_date) = {
        let model = window.model.borrow();
        let details = model.details.as_ref().unwrap();
        assert_eq!(details.session.topic.as_deref(), Some(review));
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
        assert_eq!(visible(DAY_TOPIC), id == DAY);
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
    assert!(visible(TOPIC) && window.control_text(TOPIC).is_empty());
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
    let reading = "Read the Windows accessibility guidelines for keyboard navigation";
    enter_topic(reading);
    click(ACTION);
    assert!(monitor::stop().is_none());
    click(HISTORY);
    assert_eq!(window.update_at(None, ticks() + 900_000), Some(15));
    assert_eq!(fs::read_dir(directory.join("activity")).unwrap().count(), 1);
    assert!(window.model.borrow().has_activity.contains(&false));
    assert!(!visible(SESSION));
    assert!(visible(DAY_TOPIC));
    assert_eq!(window.control_text(DAY_TOPIC), reading);
    click(FOCUS);
    click(PRESET + 2);
    click(ACTION);
    assert!(window.model.borrow().clock.running());
    click(HISTORY);
    assert_eq!(window.update_at(None, ticks() + 1_200_000), Some(20));
    assert_eq!(window.model.borrow().report.entries[0].topic, None);
    assert!(!visible(DAY_TOPIC) && !visible(SESSION));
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
    let _guard = NATIVE_WINDOW.lock().unwrap();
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
