use super::*;
use crate::activity::{Recorder, Visit};
use std::collections::BTreeSet;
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
    start: u32,
    duration: u32,
    paused: u8,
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

pub fn start(hwnd: HWND, now: u64, duration: u32) -> bool {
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
        start: now as u32,
        duration,
        paused: 0,
        recorder: Recorder::default(),
    }));
    if unsafe { IsWindowVisible(hwnd) } != 0 {
        observe(hook, unsafe { GetForegroundWindow() }, now as u32);
    }
    true
}

pub fn stop() -> Option<Vec<Visit>> {
    let mut tracking = ACTIVE.take()?;
    Some(std::mem::take(&mut tracking.recorder).finish(tracking.duration))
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

fn record(hook: HWINEVENTHOOK, time: u32, resolve: impl FnOnce() -> Option<String>) {
    let elapsed = ACTIVE.with_borrow(|active| {
        let tracking = active.as_ref()?;
        // WinEvent timestamps use the low 32 bits of the system tick counter.
        let elapsed = time.wrapping_sub(tracking.start);
        (tracking.hook == hook && tracking.paused == 0 && elapsed < tracking.duration)
            .then_some(elapsed)
    });
    if let Some(ms) = elapsed {
        // Resolve the HWND outside the borrow: Win32 calls can dispatch nested events.
        let name = resolve();
        ACTIVE.with_borrow_mut(|active| {
            if let Some(tracking) = active
                && tracking.hook == hook
                && tracking.paused == 0
            {
                tracking.recorder.change(ms, name);
            }
        });
    }
}

pub const LOCKED: u8 = 1;
pub const ASLEEP: u8 = 2;
pub const DISCONNECTED: u8 = 4;

pub fn pause(reason: u8, paused: bool) {
    let now = ticks() as u32;
    let resume = ACTIVE.with_borrow_mut(|active| {
        let tracking = active.as_mut()?;
        let elapsed = now.wrapping_sub(tracking.start);
        if elapsed >= tracking.duration {
            return None;
        }
        if paused {
            tracking.paused |= reason;
            tracking.recorder.change(elapsed, None);
        } else if tracking.paused & reason != 0 {
            tracking.paused &= !reason;
            if tracking.paused == 0 {
                return Some(tracking.hook);
            }
        }
        None
    });
    if let Some(hook) = resume {
        observe(hook, unsafe { GetForegroundWindow() }, now);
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
            | "focus-clock" => None,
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
pub fn simulate(elapsed: u32, app: &str) {
    let (hook, time) = ACTIVE.with_borrow(|active| {
        let tracking = active.as_ref().unwrap();
        (tracking.hook, tracking.start.wrapping_add(elapsed))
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
