mod apps;
mod draw;
mod monitor;
mod notify;
mod sound;
#[cfg(test)]
mod tests;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    ptr::{null, null_mut},
};
use time::{Date, OffsetDateTime};
use windows_sys::{
    Win32::{
        Foundation::*,
        Globalization::GetUserDefaultUILanguage,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64},
        UI::{
            Controls::{DRAWITEMSTRUCT, WC_BUTTONW},
            HiDpi::*,
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    },
    core::w,
};

use crate::{
    activity::{Record, Rules},
    clock::{Clock, PRESETS},
    history::{Period, Report},
};

const WIDTH: i32 = 384;
const HEIGHT: i32 = 432;
const APP_ICON: *const u16 = std::ptr::without_provenance(1); // MAKEINTRESOURCEW(1)
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const TIMER: usize = 1;
const PAGE_SIZE: usize = 5;

const FOCUS: i32 = 100;
const HISTORY: i32 = 101;
const SOUND: i32 = 102;
const SOUND_CHOICE: i32 = 103;
const PREVIEW: i32 = 104;
const APPS: i32 = 105;
const PRESET: i32 = 110;
const ACTION: i32 = 120;
const DAY: i32 = 130;
const WEEK: i32 = 131;
const MONTH: i32 = 132;
const PREVIOUS: i32 = 140;
const NEXT: i32 = 141;
const NEWER: i32 = 142;
const OLDER: i32 = 143;
const SESSION: i32 = 150;
const SESSION_END: i32 = SESSION + PAGE_SIZE as i32;
const BACK: i32 = 160;
const BY_APP: i32 = 161;
const TIMELINE: i32 = 162;

// Logical pixels at 96 DPI: left, top, width, height. Order is also the tab order.
const BUTTONS: &[(i32, [i32; 4])] = &[
    (FOCUS, [20, 6, 68, 42]),
    (HISTORY, [96, 6, 124, 42]),
    (APPS, [220, 10, 62, 32]),
    (SOUND, [282, 10, 78, 32]),
    (SOUND_CHOICE, [24, 55, 236, 32]),
    (PREVIEW, [268, 55, 92, 32]),
    (PRESET, [24, 258, 78, 38]),
    (PRESET + 1, [110, 258, 78, 38]),
    (PRESET + 2, [196, 258, 78, 38]),
    (PRESET + 3, [282, 258, 78, 38]),
    (ACTION, [24, 338, 336, 44]),
    (DAY, [24, 64, 108, 34]),
    (WEEK, [138, 64, 108, 34]),
    (MONTH, [252, 64, 108, 34]),
    (PREVIOUS, [24, 111, 36, 34]),
    (NEXT, [324, 111, 36, 34]),
    (SESSION, [146, 199, 102, 28]),
    (SESSION + 1, [146, 233, 102, 28]),
    (SESSION + 2, [146, 267, 102, 28]),
    (SESSION + 3, [146, 301, 102, 28]),
    (SESSION + 4, [146, 335, 102, 28]),
    (BACK, [24, 54, 68, 32]),
    (BY_APP, [24, 187, 164, 32]),
    (TIMELINE, [196, 187, 164, 32]),
    (NEWER, [100, 373, 36, 32]),
    (OLDER, [248, 373, 36, 32]),
];

fn zh() -> bool {
    unsafe { matches!(GetUserDefaultUILanguage(), 0x0804 | 0x1004 | 0x0004) }
}

fn tr<'a>(en: &'a str, cn: &'a str) -> &'a str {
    if zh() { cn } else { en }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn local_now() -> OffsetDateTime {
    OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc())
}

fn ticks() -> u64 {
    unsafe { GetTickCount64() }
}

fn scale(value: i32, dpi: i32) -> i32 {
    (value * dpi + 48) / 96
}

fn window_size(dpi: i32) -> (i32, i32) {
    let mut rect = RECT {
        right: scale(WIDTH, dpi),
        bottom: scale(HEIGHT, dpi),
        ..Default::default()
    };
    unsafe { AdjustWindowRectExForDpi(&mut rect, STYLE, 0, 0, dpi as u32) };
    (rect.right - rect.left, rect.bottom - rect.top)
}

struct Model {
    clock: Clock,
    path: PathBuf,
    sound: sound::Sound,
    sound_open: bool,
    history: bool,
    period: Period,
    date: Date,
    page: usize,
    report: Report,
    rules: Rules,
    has_activity: Vec<bool>,
    details: Option<apps::Details>,
    read_error: bool,
    notification_issue: Option<&'static str>,
}

impl Model {
    fn new(path: PathBuf) -> Self {
        Self {
            clock: Clock::default(),
            sound: sound::Sound::load(&path),
            rules: Rules::load(&path),
            has_activity: Vec::new(),
            details: None,
            sound_open: false,
            path,
            history: false,
            period: Period::Day,
            date: local_now().date(),
            page: 0,
            report: Report::default(),
            read_error: false,
            notification_issue: None,
        }
    }

    fn reload(&mut self) {
        let result = Report::load(&self.path, self.period, self.date);
        self.read_error = result.is_err();
        self.report = result.unwrap_or_default();
        self.has_activity = self
            .report
            .entries
            .iter()
            .map(|session| session.activity_path(&self.path).is_file())
            .collect();
        self.details = None;
        self.page = 0;
    }

    fn pages(&self) -> (usize, usize) {
        if let Some(details) = &self.details {
            (details.page, details.pages())
        } else {
            (self.page, self.report.entries.len().div_ceil(PAGE_SIZE))
        }
    }

    fn session_index(&self, id: i32) -> usize {
        self.page * PAGE_SIZE + (id - SESSION) as usize
    }

    fn visible(&self, id: i32) -> bool {
        match id {
            FOCUS | HISTORY => true,
            APPS => !self.history || self.details.is_some(),
            BACK | BY_APP | TIMELINE => self.details.is_some(),
            NEWER | OLDER => self.history && self.pages().1 > 1,
            _ if self.details.is_some() => false,
            SESSION..SESSION_END => {
                self.history
                    && self
                        .has_activity
                        .get(self.session_index(id))
                        .copied()
                        .unwrap_or(false)
            }
            SOUND_CHOICE | PREVIEW => !self.history && self.sound_open,
            DAY..=NEXT => self.history,
            _ => !self.history,
        }
    }

    fn enabled(&self, id: i32) -> bool {
        match id {
            PRESET..ACTION => !self.clock.running(),
            PREVIOUS => self.date.year() > 1601,
            NEXT => self.period.start(self.date) < self.period.start(local_now().date()),
            NEWER => self.pages().0 > 0,
            OLDER => self.pages().0 + 1 < self.pages().1,
            _ => true,
        }
    }

    fn selected(&self, id: i32) -> bool {
        match id {
            FOCUS => !self.history,
            HISTORY => self.history,
            SOUND => self.sound_open,
            BY_APP | TIMELINE => self
                .details
                .as_ref()
                .is_some_and(|d| d.timeline == (id == TIMELINE)),
            PRESET..ACTION => PRESETS.get((id - PRESET) as usize) == Some(&self.clock.minutes()),
            DAY => self.period == Period::Day,
            WEEK => self.period == Period::Week,
            MONTH => self.period == Period::Month,
            _ => false,
        }
    }

    fn label(&self, id: i32) -> String {
        match id {
            FOCUS => tr("Focus", "专注"),
            HISTORY => tr("Retrospective", "回顾"),
            APPS if self.details.is_some() => tr("Rules ▾", "规则 ▾"),
            APPS => tr("Apps ▾", "应用 ▾"),
            SESSION..SESSION_END => tr("Activity ›", "使用详情 ›"),
            BACK => tr("‹ Day", "‹ 返回"),
            BY_APP => tr("By app", "按应用"),
            TIMELINE => tr("Timeline", "时间线"),
            SOUND => tr("Sound", "提示音"),
            SOUND_CHOICE => return self.sound.label.clone(),
            PREVIEW => tr("Preview", "试听"),
            PRESET..ACTION => {
                let min = PRESETS[(id - PRESET) as usize];
                return format!("{min} {}", tr("min", "分钟"));
            }
            ACTION if self.clock.running() => tr("Cancel session", "取消专注"),
            ACTION if self.clock.complete() => tr("Start again", "再次开始"),
            ACTION => tr("Start focus", "开始专注"),
            DAY => tr("Day", "日"),
            WEEK => tr("Week", "周"),
            MONTH => tr("Month", "月"),
            PREVIOUS => tr("Previous period", "上一时段"),
            NEXT => tr("Next period", "下一时段"),
            NEWER => tr("Newer sessions", "上一页"),
            OLDER => tr("Older sessions", "下一页"),
            _ => "",
        }
        .into()
    }

    fn command(&mut self, id: i32, now: u64) {
        if !self.visible(id) || !self.enabled(id) {
            return;
        }
        if matches!(id, FOCUS | HISTORY | ACTION) {
            self.sound_open = false;
        }
        match id {
            FOCUS => {
                self.history = false;
                self.details = None;
            }
            BACK => {
                let page = self.page;
                self.reload();
                self.page = page.min(self.pages().1.saturating_sub(1));
            }
            BY_APP | TIMELINE => {
                if let Some(details) = &mut self.details {
                    details.timeline = id == TIMELINE;
                    details.page = 0;
                }
            }
            SOUND => self.sound_open = !self.sound_open,
            HISTORY | DAY | WEEK | MONTH => {
                self.history = true;
                if id == HISTORY {
                    self.date = local_now().date();
                }
                self.period = match id {
                    DAY => Period::Day,
                    WEEK => Period::Week,
                    MONTH => Period::Month,
                    _ => self.period,
                };
                self.reload();
            }
            PRESET..ACTION => {
                if let Some(&minutes) = PRESETS.get((id - PRESET) as usize) {
                    self.clock.select(minutes);
                }
            }
            ACTION if self.clock.running() => self.clock.cancel(),
            ACTION => self.clock.start(local_now(), now),
            PREVIOUS | NEXT => {
                self.date = self.period.step(self.date, id == NEXT);
                self.reload();
            }
            NEWER | OLDER => {
                let page = self
                    .details
                    .as_mut()
                    .map_or(&mut self.page, |d| &mut d.page);
                if id == NEWER {
                    *page -= 1;
                } else {
                    *page += 1;
                }
            }
            _ => {}
        }
    }
}

struct Window {
    hwnd: HWND,
    model: RefCell<Model>,
    sender: Option<notify::Sender>,
    player: sound::Player,
    dpi: Cell<i32>,
    colors: Cell<draw::Colors>,
}

impl Window {
    fn create(path: PathBuf, sender: Option<notify::Sender>) -> Option<Box<Self>> {
        unsafe {
            let instance = GetModuleHandleW(null());
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                hInstance: instance,
                lpszClassName: w!("FocusClockWindow"),
                lpfnWndProc: Some(window_proc),
                // Leave hIconSm unset so Windows selects the small image from the same group.
                hIcon: LoadIconW(instance, APP_ICON),
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            RegisterClassExW(&class);
            let (width, height) = window_size(GetDpiForSystem() as i32);
            let hwnd = CreateWindowExW(
                0,
                class.lpszClassName,
                wide(tr("Focus Clock", "专注时钟")).as_ptr(),
                STYLE,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                width,
                height,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let window = Box::new(Self {
                hwnd,
                model: RefCell::new(Model::new(path)),
                sender,
                player: sound::Player::default(),
                dpi: Cell::new(GetDpiForWindow(hwnd) as i32),
                colors: Cell::new(draw::Colors::system(hwnd)),
            });
            // The box stays at a stable address until the message loop ends after WM_DESTROY.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*window as *const Self) as isize);
            for &(id, _) in BUTTONS {
                let button = CreateWindowExW(
                    0,
                    WC_BUTTONW,
                    wide(&window.model.borrow().label(id)).as_ptr(),
                    WS_CHILD | WS_TABSTOP | BS_OWNERDRAW as u32,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                if button.is_null() {
                    DestroyWindow(hwnd);
                    return None;
                }
            }
            window.layout();
            window.refresh();
            Some(window)
        }
    }

    fn layout(&self) {
        let dpi = self.dpi.get();
        for &(id, [x, y, w, h]) in BUTTONS {
            unsafe {
                SetWindowPos(
                    GetDlgItem(self.hwnd, id),
                    null_mut(),
                    scale(x, dpi),
                    scale(y, dpi),
                    scale(w, dpi),
                    scale(h, dpi),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }

    fn refresh(&self) {
        let model = self.model.borrow();
        unsafe {
            let title = if model.clock.complete() && model.history {
                tr("Session complete – Focus Clock", "专注已完成 – 专注时钟")
            } else {
                tr("Focus Clock", "专注时钟")
            };
            SetWindowTextW(self.hwnd, wide(title).as_ptr());
            for &(id, _) in BUTTONS {
                let button = GetDlgItem(self.hwnd, id);
                let visible = model.visible(id);
                if matches!(id, ACTION | SOUND_CHOICE | APPS) {
                    SetWindowTextW(button, wide(&model.label(id)).as_ptr());
                }
                EnableWindow(button, model.enabled(id).into());
                ShowWindow(button, if visible { SW_SHOWNA } else { SW_HIDE });
            }
            RedrawWindow(
                self.hwnd,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
    }

    fn alert(&self, text: &str) {
        unsafe {
            MessageBoxW(
                self.hwnd,
                wide(text).as_ptr(),
                wide(tr("Focus Clock", "专注时钟")).as_ptr(),
                MB_OK | MB_ICONWARNING,
            );
        }
    }

    fn update(&self, command: Option<i32>) {
        if let Some(minutes) = self.update_at(command, ticks()) {
            let sound = self.model.borrow().sound.clone();
            self.player.stop();
            if let Some(issue) =
                notify::show(self.sender.as_ref(), self.hwnd, minutes, sound.event())
            {
                self.notification_failed(issue);
            } else if sound.event().is_none() {
                self.play(sound, false);
            }
        } else if let Some(id @ (SOUND_CHOICE | PREVIEW)) = command {
            self.sound_action(id);
        } else if command == Some(APPS) {
            self.app_settings();
        }
    }

    fn play(&self, sound: sound::Sound, preview: bool) {
        let hwnd = self.hwnd as usize;
        let failed = move || unsafe {
            PostMessageW(hwnd as HWND, sound::FAILED, preview as usize, 0);
        };
        if self.player.play(sound, failed).is_err() {
            failed();
        }
    }

    fn sound_action(&self, id: i32) {
        if !self.model.borrow().visible(id) {
            return;
        }
        let sound = self.model.borrow().sound.clone();
        if id == PREVIEW {
            self.play(sound, true);
            return;
        }
        let button = unsafe { GetDlgItem(self.hwnd, SOUND_CHOICE) };
        // The native menu can dispatch timer messages while it is open.
        if let Some(choice) = sound.pick(self.hwnd, button) {
            self.select_sound(choice);
        }
    }

    fn select_sound(&self, choice: sound::Sound) {
        self.player.stop();
        if choice.save(&self.model.borrow().path).is_err() {
            self.alert(tr("Could not save the sound.", "无法保存提示音设置。"));
            return;
        }
        self.model.borrow_mut().sound = choice;
        self.refresh();
    }

    fn notification_failed(&self, issue: &'static str) {
        self.model.borrow_mut().notification_issue = Some(issue);
        unsafe { InvalidateRect(self.hwnd, null(), 0) };
    }

    fn update_at(&self, command: Option<i32>, now: u64) -> Option<u8> {
        let mut model = self.model.borrow_mut();
        let mut warning = None;
        let was_running = model.clock.running();
        let finished = model.clock.finish_if_due(now);
        if let Some(session) = &finished {
            let visits = monitor::stop();
            model.notification_issue = None;
            if session.append(&model.path).is_err() {
                warning = Some(tr(
                    "Session complete, but the history could not be saved.",
                    "专注已完成，但无法保存记录。",
                ));
            } else if let Some(visits) = visits
                && session
                    .save_activity(
                        &model.path,
                        &Record {
                            rules: model.rules.clone(),
                            visits,
                        },
                    )
                    .is_err()
            {
                warning = Some(tr(
                    "Session saved, but app activity could not be saved.",
                    "专注记录已保存，但应用使用记录保存失败。",
                ));
            }
            if model.history && model.details.is_none() {
                model.date = session.end.date();
                model.reload();
            }
        }
        if let Some(id) = command {
            // A click on Cancel at the deadline must not start a second session.
            if (SESSION..SESSION_END).contains(&id) && model.visible(id) {
                let session = &model.report.entries[model.session_index(id)];
                match apps::Details::load(session, &model.path) {
                    Ok(details) => model.details = Some(details),
                    Err(_) => {
                        warning = Some(tr("Could not read app activity.", "无法读取应用使用记录。"))
                    }
                }
            } else if id != ACTION || finished.is_none() {
                model.command(id, now);
            }
        }
        let visible = !model.history && unsafe { IsIconic(self.hwnd) == 0 };
        unsafe { KillTimer(self.hwnd, TIMER) };
        if model.clock.running() {
            let left = model.clock.remaining_ms(ticks()).max(1);
            let delay = if visible { (left - 1) % 1000 + 1 } else { left };
            if unsafe { SetTimer(self.hwnd, TIMER, delay as u32, None) } == 0 {
                model.clock.cancel();
                warning = Some(tr(
                    "Windows could not start the timer.",
                    "Windows 无法启动计时器。",
                ));
            }
        }
        if !was_running
            && model.clock.running()
            && model.rules.enabled
            && !monitor::start(self.hwnd, now, model.clock.remaining_ms(now) as u32)
        {
            warning = Some(tr(
                "Focus started without app tracking.",
                "已开始专注，但无法记录应用使用情况。",
            ));
        } else if was_running && !model.clock.running() && finished.is_none() {
            monitor::stop();
        }
        drop(model);
        if finished.is_some() || command.is_some() || warning.is_some() {
            self.refresh();
        } else if visible {
            unsafe { InvalidateRect(self.hwnd, null(), 0) };
        }
        if let Some(message) = warning {
            self.alert(message);
        }
        finished.map(|session| session.minutes)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Window;
        let Some(window) = ptr.as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_COMMAND if wp >> 16 == 0 && lp != 0 => window.update(Some((wp & 0xffff) as i32)),
            WM_TIMER if wp == TIMER => window.update(None),
            WM_SIZE => window.update(None),
            WM_WTSSESSION_CHANGE => match wp as u32 {
                WTS_SESSION_LOCK => monitor::pause(monitor::LOCKED, true),
                WTS_SESSION_UNLOCK => monitor::pause(monitor::LOCKED, false),
                WTS_REMOTE_DISCONNECT | WTS_CONSOLE_DISCONNECT => {
                    monitor::pause(monitor::DISCONNECTED, true)
                }
                WTS_REMOTE_CONNECT | WTS_CONSOLE_CONNECT => {
                    monitor::pause(monitor::DISCONNECTED, false)
                }
                _ => {}
            },
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
                monitor::pause(monitor::ASLEEP, true);
                return 1;
            }
            WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC as usize => {
                monitor::pause(monitor::ASLEEP, false);
                window.update(None);
                return 1;
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                window.colors.set(draw::Colors::system(hwnd));
                window.refresh();
            }
            WM_DPICHANGED => {
                let rect = &*(lp as *const RECT);
                let dpi = (wp & 0xffff) as i32;
                window.dpi.set(dpi);
                let (width, height) = window_size(dpi);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    rect.left,
                    rect.top,
                    width,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                window.layout();
                window.refresh();
            }
            WM_PAINT => draw::paint(window),
            WM_DRAWITEM => {
                draw::button(window, &*(lp as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_ERASEBKGND => return 1,
            WM_CLOSE => {
                window.update(None);
                let running = window.model.borrow().clock.running();
                if !running
                    || MessageBoxW(
                        hwnd,
                        wide(tr(
                            "Cancel the current session and close?",
                            "取消本次专注并关闭？",
                        ))
                        .as_ptr(),
                        wide(tr("Focus Clock", "专注时钟")).as_ptr(),
                        MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                    ) == IDYES
                {
                    DestroyWindow(hwnd);
                }
            }
            notify::ACTIVATED => {
                ShowWindow(hwnd, SW_RESTORE);
                SetForegroundWindow(hwnd);
            }
            notify::FAILED => window.notification_failed(notify::unavailable()),
            sound::FAILED if wp != 0 => {
                window.alert(tr("Could not play the preview.", "无法试听。"))
            }
            sound::FAILED => {
                window.notification_failed(tr("Could not play sound", "无法播放提示音"))
            }
            WM_DESTROY => {
                monitor::stop();
                window.player.stop();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
        0
    }
}

pub fn run() {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let window = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("FocusClock").join("sessions.csv"))
            .and_then(|path| Window::create(path, notify::Sender::register().ok()));
        let Some(window) = window else {
            MessageBoxW(
                null_mut(),
                wide(tr("Could not open Focus Clock.", "无法打开专注时钟。")).as_ptr(),
                wide(tr("Focus Clock", "专注时钟")).as_ptr(),
                MB_OK | MB_ICONERROR,
            );
            return;
        };
        ShowWindow(window.hwnd, SW_SHOW);
        SetFocus(GetDlgItem(window.hwnd, ACTION));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == WM_KEYDOWN
                && msg.wParam == VK_ESCAPE as usize
                && window.model.borrow().details.is_some()
            {
                window.update(Some(BACK));
                SetFocus(GetDlgItem(window.hwnd, DAY));
            } else if msg.message == WM_KEYDOWN
                && msg.wParam == VK_ESCAPE as usize
                && window.model.borrow().sound_open
            {
                window.update(Some(SOUND));
                SetFocus(GetDlgItem(window.hwnd, SOUND));
            } else if msg.message == WM_KEYDOWN
                && msg.wParam == VK_RETURN as usize
                && IsChild(window.hwnd, msg.hwnd) != 0
            {
                if msg.lParam & (1 << 30) == 0 {
                    SendMessageW(msg.hwnd, BM_CLICK, 0, 0);
                }
            } else if IsDialogMessageW(window.hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
