use super::*;
use crate::{
    activity::{Recorder, Visit},
    usage::{Change, Log},
};
use std::{collections::BTreeSet, io};
use windows_sys::Win32::{
    System::{RemoteDesktop::*, Threading::*},
    UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
};

// Out-of-context callbacks run on the thread that installed the hook. Keep
// the recording independent of the window model, including during modal menus.
thread_local! {
    static ACTIVE: RefCell<Option<Tracking>> = const { RefCell::new(None) };
}

struct Tracking {
    hook: HWINEVENTHOOK,
    hwnd: HWND,
    registered: bool,
    paused: u8,
    focus: Option<Focus>,
    usage: Option<Log>,
    last_event: u64,
}

struct Focus {
    start: u32,
    duration: u32,
    recorder: Recorder,
}

impl Drop for Tracking {
    fn drop(&mut self) {
        unsafe {
            UnhookWinEvent(self.hook);
            if self.registered {
                WTSUnRegisterSessionNotification(self.hwnd);
            }
        }
    }
}

fn ensure_hook(hwnd: HWND) -> bool {
    if ACTIVE.with_borrow(Option::is_some) {
        return true;
    }
    let hook = unsafe {
        SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            null_mut(),
            Some(foreground),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        )
    };
    if hook.is_null() {
        return false;
    }
    let registered = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) != 0 };
    ACTIVE.set(Some(Tracking {
        hook,
        hwnd,
        registered,
        paused: 0,
        focus: None,
        usage: None,
        last_event: 0,
    }));
    true
}

fn release_if_unused() {
    if ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|a| a.focus.is_none() && a.usage.is_none())
    }) {
        ACTIVE.take();
    }
}

pub fn start(hwnd: HWND, now: u64, duration: u32) -> bool {
    if !ensure_hook(hwnd) {
        return false;
    }
    let hook = ACTIVE.with_borrow_mut(|active| {
        let tracking = active.as_mut().unwrap();
        tracking.focus = Some(Focus {
            start: now as u32,
            duration,
            recorder: Recorder::default(),
        });
        tracking.hook
    });
    if unsafe { IsWindowVisible(hwnd) } != 0 {
        observe_current(hook, now as u32);
    }
    true
}

pub fn stop() -> Option<Vec<Visit>> {
    let focus = ACTIVE.with_borrow_mut(|active| active.as_mut()?.focus.take())?;
    release_if_unused();
    Some(focus.recorder.finish(focus.duration))
}

pub fn start_usage(hwnd: HWND, log: Log) -> bool {
    if !ensure_hook(hwnd) {
        return false;
    }
    let hook = ACTIVE.with_borrow_mut(|active| {
        let tracking = active.as_mut()?;
        if !tracking.registered {
            return None;
        }
        tracking.usage = Some(log);
        Some(tracking.hook)
    });
    let Some(hook) = hook else {
        release_if_unused();
        return false;
    };
    observe_current(hook, ticks() as u32);
    true
}

pub fn flush_usage(stop: bool) -> io::Result<()> {
    let now = local_now();
    let result = ACTIVE.with_borrow_mut(|active| {
        let Some(tracking) = active else {
            return Ok(());
        };
        let Some(log) = &mut tracking.usage else {
            return Ok(());
        };
        let result = log.flush(now);
        if stop || result.is_err() {
            tracking.usage = None;
        }
        result
    });
    release_if_unused();
    result
}

unsafe extern "system" fn foreground(
    hook: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    _: i32,
    _: i32,
    _: u32,
    time: u32,
) {
    observe(hook, hwnd, time);
}

fn observe(hook: HWINEVENTHOOK, hwnd: HWND, time: u32) {
    record(hook, time, || app_name(hwnd));
}

fn observe_current(hook: HWINEVENTHOOK, time: u32) {
    // Hidden-window tests supply their own events, never the user's active window.
    let hwnd = if cfg!(test) {
        null_mut()
    } else {
        unsafe { GetForegroundWindow() }
    };
    observe(hook, hwnd, time);
}

fn record(hook: HWINEVENTHOOK, time: u32, resolve: impl FnOnce() -> Option<String>) {
    if !ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .is_some_and(|t| t.hook == hook && t.paused == 0)
    }) {
        return;
    }
    // Resolve the HWND outside the borrow: Win32 calls can dispatch nested events.
    let name = resolve();
    let now = ticks();
    // WinEvent timestamps use the low 32 bits of the system tick counter.
    let age = (now as u32).wrapping_sub(time);
    let event = now.saturating_sub(u64::from(age));
    ACTIVE.with_borrow_mut(|active| {
        let Some(tracking) = active else { return };
        if tracking.hook != hook || tracking.paused != 0 {
            return;
        }
        if let Some(focus) = &mut tracking.focus {
            let elapsed = time.wrapping_sub(focus.start);
            if elapsed < focus.duration {
                focus.recorder.change(elapsed, name.clone());
            }
        }
        if let Some(log) = &mut tracking.usage
            && event >= tracking.last_event
        {
            tracking.last_event = event;
            let at = local_now() - time::Duration::milliseconds(age.into());
            log.change(at, Change::Foreground(name));
        }
    });
}

pub const LOCKED: u8 = 1;
pub const ASLEEP: u8 = 2;
pub const DISCONNECTED: u8 = 4;

pub fn pause(reason: u8, paused: bool) {
    let now = ticks();
    let resume = ACTIVE.with_borrow_mut(|active| {
        let tracking = active.as_mut()?;
        if paused {
            tracking.paused |= reason;
            if let Some(focus) = &mut tracking.focus {
                let elapsed = (now as u32).wrapping_sub(focus.start);
                if elapsed < focus.duration {
                    focus.recorder.change(elapsed, None);
                }
            }
            if let Some(log) = &mut tracking.usage {
                log.change(local_now(), Change::Pause);
            }
        } else if tracking.paused & reason != 0 {
            tracking.paused &= !reason;
            if tracking.paused == 0 {
                tracking.last_event = now;
                return Some(tracking.hook);
            }
        }
        None
    });
    if let Some(hook) = resume {
        observe_current(hook, now as u32);
    }
}

fn app_name(hwnd: HWND) -> Option<String> {
    unsafe {
        let mut pid = 0;
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid == std::process::id()
        {
            return None;
        }
        let mut class = [0; 64];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32);
        if matches!(
            String::from_utf16_lossy(&class[..len as usize]).as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Progman"
                | "WorkerW"
                | "TaskSwitcherWnd"
                | "MultitaskingViewFrame"
        ) {
            return None;
        }
        process_name(pid)
    }
}

fn process_name(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut path = vec![0; 32768];
        let mut len = path.len() as u32;
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        let file = path[..len as usize].rsplit(|&c| c == b'\\' as u16).next()?;
        let file = String::from_utf16_lossy(file).to_lowercase();
        let app = file.strip_suffix(".exe").unwrap_or(&file);
        match app {
            ""
            | "lockapp"
            | "logonui"
            | "shellexperiencehost"
            | "startmenuexperiencehost"
            | "searchhost"
            | "textinputhost"
            | "focus-clock"
            | APP_NAME => None,
            _ => Some(app.to_owned()),
        }
    }
}

// Only enumerate visible candidates when the user opens the Focus apps picker.
pub fn candidates() -> BTreeSet<String> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> i32 {
        unsafe {
            if IsWindowVisible(hwnd) != 0
                && GetWindow(hwnd, GW_OWNER).is_null()
                && GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW == 0
                && let Some(app) = app_name(hwnd)
            {
                (*(data as *mut BTreeSet<String>)).insert(app);
            }
        }
        1
    }
    let mut apps = BTreeSet::new();
    unsafe { EnumWindows(Some(collect), (&raw mut apps) as LPARAM) };
    apps
}

#[cfg(test)]
pub fn simulate_usage(app: &str) {
    let hook = ACTIVE.with_borrow(|active| active.as_ref().unwrap().hook);
    record(hook, ticks() as u32, || Some(app.into()));
}

#[cfg(test)]
pub fn simulate(elapsed: u32, app: &str) {
    let (hook, time) = ACTIVE.with_borrow(|active| {
        let tracking = active.as_ref().unwrap();
        (
            tracking.hook,
            tracking.focus.as_ref().unwrap().start.wrapping_add(elapsed),
        )
    });
    record(hook, time, || Some(app.into()));
}

#[cfg(test)]
#[test]
fn process_lookup_returns_only_the_executable_stem() {
    let name = process_name(std::process::id()).unwrap();
    let exe = std::env::current_exe().unwrap();
    assert_eq!(
        name,
        exe.file_stem().unwrap().to_string_lossy().to_lowercase()
    );
}
