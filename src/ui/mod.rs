mod apps;
mod background;
mod draw;
mod monitor;
mod notify;
mod sound;
#[cfg(test)]
mod tests;
mod tray;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::OnceLock,
};
use time::{Date, OffsetDateTime};
use windows::Win32::System::WinRT::{
    RO_INIT_SINGLETHREADED, RO_INIT_TYPE, RoInitialize, RoUninitialize,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Globalization::GetUserDefaultUILanguage,
        Graphics::Gdi::*,
        System::{LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount64},
        UI::{
            Controls::{DRAWITEMSTRUCT, WC_BUTTONW, WC_EDITW, WC_STATICW},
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
    usage::{self, Tracking},
};

const WIDTH: i32 = 384;
const HEIGHT: i32 = 432;
const APP_NAME: &str = env!("CARGO_PKG_NAME");
const APP_ICON: *const u16 = std::ptr::without_provenance(1); // MAKEINTRESOURCEW(1)
const WINDOW_CLASS: *const u16 = w!("FocusClockWindow");
const STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
const TIMER: usize = 1;
const CHECKPOINT_TIMER: usize = 2;
const CHECKPOINT_MS: u32 = 60_000;
const PAGE_SIZE: usize = 4;
const TOPIC_FRAME: [i32; 4] = [130, 306, 230, 38];
const USAGE_TIMELINE: [i32; 4] = [24, 228, 336, 12];
const USAGE_BARS: [i32; 4] = [24, 188, 336, 49];

const FOCUS: i32 = 100;
const HISTORY: i32 = 101;
const SOUND: i32 = 102;
const SOUND_CHOICE: i32 = 103;
const PREVIEW: i32 = 104;
const APPS: i32 = 105;
const TOPIC_LABEL: i32 = 106;
const TOPIC: i32 = 107;
const USAGE: i32 = 108;
const OPTIONS: i32 = 109;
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
const DAY_TOPIC: i32 = 170;
const DAY_TOPIC_END: i32 = DAY_TOPIC + PAGE_SIZE as i32;
const ENABLE_USAGE: i32 = 180;

const fn day_row_y(row: i32) -> i32 {
    196 + row * 44
}

// Logical pixels at 96 DPI: left, top, width, height. Order is also the tab order.
const CONTROLS: &[(i32, [i32; 4])] = &[
    (FOCUS, [4, 6, 58, 42]),
    (HISTORY, [62, 6, 110, 42]),
    (USAGE, [172, 6, 88, 42]),
    (APPS, [260, 10, 60, 32]),
    (SOUND, [320, 10, 60, 32]),
    (OPTIONS, [264, 10, 116, 32]),
    (SOUND_CHOICE, [24, 55, 236, 32]),
    (PREVIEW, [268, 55, 92, 32]),
    (PRESET, [24, 258, 78, 38]),
    (PRESET + 1, [110, 258, 78, 38]),
    (PRESET + 2, [196, 258, 78, 38]),
    (PRESET + 3, [282, 258, 78, 38]),
    (TOPIC_LABEL, [24, 316, 106, 22]),
    (TOPIC, [140, 316, 210, 22]),
    (ACTION, [24, 356, 336, 44]),
    (DAY, [24, 64, 108, 34]),
    (WEEK, [138, 64, 108, 34]),
    (MONTH, [252, 64, 108, 34]),
    (PREVIOUS, [24, 111, 36, 34]),
    (NEXT, [324, 111, 36, 34]),
    (BACK, [24, 54, 68, 32]),
    (BY_APP, [24, 187, 164, 32]),
    (TIMELINE, [196, 187, 164, 32]),
    (ENABLE_USAGE, [94, 277, 196, 36]),
];

fn controls() -> impl Iterator<Item = (i32, [i32; 4])> {
    let rows = (0..PAGE_SIZE as i32).flat_map(|row| {
        let y = day_row_y(row);
        [
            (DAY_TOPIC + row, [24, y + 1, 230, 22]),
            (SESSION + row, [258, y + 8, 102, 28]),
        ]
    });
    CONTROLS
        .iter()
        .copied()
        .chain(rows)
        .chain([(NEWER, [100, 373, 36, 32]), (OLDER, [248, 373, 36, 32])])
}

fn zh() -> bool {
    unsafe { matches!(GetUserDefaultUILanguage(), 0x0804 | 0x1004 | 0x0004) }
}

fn tr<'a>(en: &'a str, cn: &'a str) -> &'a str {
    if zh() { cn } else { en }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

// Each successful initialization must be balanced on the same thread.
struct Apartment(std::marker::PhantomData<*mut ()>);

impl Apartment {
    fn new(model: RO_INIT_TYPE) -> windows::core::Result<Self> {
        unsafe { RoInitialize(model)? };
        Ok(Self(std::marker::PhantomData))
    }

    fn ui() -> windows::core::Result<Self> {
        Self::new(RO_INIT_SINGLETHREADED)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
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

fn scaled_rect([x, y, width, height]: [i32; 4], dpi: i32) -> RECT {
    RECT {
        left: scale(x, dpi),
        top: scale(y, dpi),
        right: scale(x + width, dpi),
        bottom: scale(y + height, dpi),
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Focus,
    History,
    Usage,
}

struct Model {
    clock: Clock,
    path: PathBuf,
    sound: sound::Sound,
    sound_open: bool,
    view: View,
    period: Period,
    date: Date,
    page: usize,
    report: Report,
    usage: usage::Report,
    timeline: bool,
    settings: usage::Settings,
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
            settings: usage::Settings::load(&path),
            usage: usage::Report::default(),
            timeline: false,
            has_activity: Vec::new(),
            details: None,
            sound_open: false,
            path,
            view: View::Focus,
            period: Period::Day,
            date: local_now().date(),
            page: 0,
            report: Report::default(),
            read_error: false,
            notification_issue: None,
        }
    }

    fn reload(&mut self) {
        self.details = None;
        self.page = 0;
        if self.view == View::Usage {
            let result = usage::Report::load(&self.path, self.period, self.date);
            self.read_error = result.is_err();
            self.usage = result.unwrap_or_default();
            self.timeline &= self.period == Period::Day && !self.usage.visits.is_empty();
            return;
        }
        let result = Report::load(&self.path, self.period, self.date);
        self.read_error = result.is_err();
        self.report = result.unwrap_or_default();
        self.has_activity = self
            .report
            .entries
            .iter()
            .map(|session| session.activity_path(&self.path).is_file())
            .collect();
    }

    fn pages(&self) -> (usize, usize) {
        if let Some(details) = &self.details {
            (details.page, details.pages())
        } else if self.view == View::Usage {
            let rows = if self.timeline {
                self.usage.visits.len()
            } else {
                self.usage.apps.len()
            };
            (self.page, rows.div_ceil(PAGE_SIZE))
        } else {
            (self.page, self.report.entries.len().div_ceil(PAGE_SIZE))
        }
    }

    fn session_index(&self, row: i32) -> usize {
        self.page * PAGE_SIZE + row as usize
    }

    fn day_topic(&self, id: i32) -> Option<&str> {
        self.report
            .entries
            .get(self.session_index(id - DAY_TOPIC))?
            .topic
            .as_deref()
    }

    fn usage_chart(&self) -> Option<[i32; 4]> {
        if self.view != View::Usage || self.usage.apps.is_empty() {
            return None;
        }
        if self.period == Period::Day {
            return (!self.usage.visits.is_empty()).then_some(USAGE_TIMELINE);
        }
        Some(USAGE_BARS)
    }

    fn select_chart(&mut self, x: i32, width: i32) {
        if self.period == Period::Day {
            let at = (x as u64 * 86_400_000 / width as u64) as u32;
            let index = self
                .usage
                .visits
                .iter()
                .position(|v| v.end_ms > at)
                .unwrap_or_else(|| self.usage.visits.len().saturating_sub(1));
            self.timeline = true;
            self.page = index / PAGE_SIZE;
        } else {
            let start = self.period.start(self.date);
            let index = ((x + 1) * i32::from(self.period.length(start)) - 1) / width;
            let day = start + time::Duration::days(index.into());
            if day <= local_now().date() {
                self.date = day;
                self.period = Period::Day;
                self.reload();
            }
        }
    }

    fn visible(&self, id: i32) -> bool {
        match id {
            FOCUS | HISTORY | USAGE => true,
            APPS => self.view == View::Focus || self.details.is_some(),
            OPTIONS => self.view == View::Usage,
            ENABLE_USAGE => {
                self.view == View::Usage
                    && self.settings.tracking != Tracking::On
                    && self.usage.apps.is_empty()
                    && !self.read_error
            }
            BY_APP | TIMELINE if self.view == View::Usage => {
                self.period == Period::Day && !self.usage.apps.is_empty()
            }
            BACK | BY_APP | TIMELINE => self.details.is_some(),
            NEWER | OLDER => self.view != View::Focus && self.pages().1 > 1,
            _ if self.details.is_some() => false,
            TOPIC_LABEL | TOPIC => self.view == View::Focus && !self.clock.running(),
            DAY_TOPIC..DAY_TOPIC_END => self.view == View::History && self.day_topic(id).is_some(),
            SESSION..SESSION_END => {
                self.view == View::History
                    && self
                        .has_activity
                        .get(self.session_index(id - SESSION))
                        .copied()
                        .unwrap_or(false)
            }
            SOUND_CHOICE | PREVIEW => self.view == View::Focus && self.sound_open,
            DAY..=NEXT => self.view != View::Focus,
            _ => self.view == View::Focus,
        }
    }

    fn enabled(&self, id: i32) -> bool {
        match id {
            PRESET..ACTION => !self.clock.running(),
            TIMELINE if self.view == View::Usage => !self.usage.visits.is_empty(),
            PREVIOUS => self.date.year() > 1601,
            NEXT => self.period.start(self.date) < self.period.start(local_now().date()),
            NEWER => self.pages().0 > 0,
            OLDER => self.pages().0 + 1 < self.pages().1,
            _ => true,
        }
    }

    fn selected(&self, id: i32) -> bool {
        match id {
            FOCUS => self.view == View::Focus,
            HISTORY => self.view == View::History,
            USAGE => self.view == View::Usage,
            SOUND => self.sound_open,
            BY_APP | TIMELINE if self.view == View::Usage => self.timeline == (id == TIMELINE),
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
            USAGE => tr("App usage", "应用使用"),
            OPTIONS => match self.settings.tracking {
                Tracking::Off => tr("Tracking off ▾", "记录已关闭 ▾"),
                Tracking::Paused => tr("Paused ▾", "记录已暂停 ▾"),
                Tracking::On => tr("Tracking on ▾", "正在记录 ▾"),
            },
            ENABLE_USAGE if self.settings.tracking == Tracking::Paused => {
                tr("Resume tracking", "继续记录")
            }
            ENABLE_USAGE => tr("Enable tracking", "开启记录"),
            APPS if self.details.is_some() => tr("Rules ▾", "规则 ▾"),
            APPS => tr("Apps ▾", "应用 ▾"),
            TOPIC_LABEL => tr("Topic (optional)", "主题（可选）"),
            DAY_TOPIC..DAY_TOPIC_END => self.day_topic(id).unwrap_or_default(),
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
            NEWER => tr("Previous page", "上一页"),
            OLDER => tr("Next page", "下一页"),
            _ => "",
        }
        .into()
    }

    fn command(&mut self, id: i32, now: u64, topic: &str) {
        if !self.visible(id) || !self.enabled(id) {
            return;
        }
        if matches!(id, FOCUS | HISTORY | USAGE | ACTION) {
            self.sound_open = false;
        }
        if matches!(id, FOCUS | HISTORY) && self.view == View::Usage {
            self.usage = usage::Report::default();
            self.period = Period::Day;
        }
        match id {
            FOCUS => {
                self.view = View::Focus;
                self.details = None;
            }
            BACK => {
                let page = self.page;
                self.reload();
                self.page = page.min(self.pages().1.saturating_sub(1));
            }
            BY_APP | TIMELINE => {
                if self.view == View::Usage {
                    self.timeline = id == TIMELINE;
                    self.page = 0;
                } else if let Some(details) = &mut self.details {
                    details.timeline = id == TIMELINE;
                    details.page = 0;
                }
            }
            SOUND => self.sound_open = !self.sound_open,
            HISTORY | USAGE | DAY | WEEK | MONTH => {
                if matches!(id, HISTORY | USAGE) {
                    self.view = if id == USAGE {
                        View::Usage
                    } else {
                        View::History
                    };
                    self.date = local_now().date();
                    self.timeline = false;
                }
                self.period = match id {
                    USAGE | DAY => Period::Day,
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
            ACTION => self.clock.start(local_now(), now, topic),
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
    topic_font: Cell<HFONT>,
    taskbar_created: u32,
    tray_available: Cell<bool>,
    last_maintenance: Cell<Date>,
}

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            // A test or message loop can return before WM_DESTROY clears this pointer.
            if GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) == self as *const Self as isize {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                DestroyWindow(self.hwnd);
            }
            DeleteObject(self.topic_font.get());
        }
    }
}

impl Window {
    fn create(path: PathBuf, sender: Option<notify::Sender>) -> Option<Box<Self>> {
        static REGISTERED: OnceLock<bool> = OnceLock::new();
        unsafe {
            let instance = GetModuleHandleW(null());
            if !REGISTERED.get_or_init(|| {
                RegisterClassExW(&WNDCLASSEXW {
                    cbSize: size_of::<WNDCLASSEXW>() as u32,
                    hInstance: instance,
                    lpszClassName: WINDOW_CLASS,
                    lpfnWndProc: Some(window_proc),
                    // Leave hIconSm unset so Windows selects the small image from the same group.
                    hIcon: LoadIconW(instance, APP_ICON),
                    hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                    ..Default::default()
                }) != 0
            }) {
                return None;
            }
            let (width, height) = window_size(GetDpiForSystem() as i32);
            let hwnd = CreateWindowExW(
                0,
                WINDOW_CLASS,
                wide(APP_NAME).as_ptr(),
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
                topic_font: Cell::new(null_mut()),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
                tray_available: Cell::new(false),
                last_maintenance: Cell::new(local_now().date()),
            });
            // The box stays at a stable address until the message loop ends after WM_DESTROY.
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&*window as *const Self) as isize);
            for (id, _) in controls() {
                let (class, style) = match id {
                    TOPIC_LABEL => (WC_STATICW, 0),
                    TOPIC => (WC_EDITW, WS_TABSTOP | ES_AUTOHSCROLL as u32),
                    _ => (WC_BUTTONW, WS_TABSTOP | BS_OWNERDRAW as u32),
                };
                let control = CreateWindowExW(
                    0,
                    class,
                    wide(&window.model.borrow().label(id)).as_ptr(),
                    WS_CHILD | style,
                    0,
                    0,
                    0,
                    0,
                    hwnd,
                    id as HMENU,
                    instance,
                    null(),
                );
                if control.is_null() {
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
        let font = draw::topic_font(dpi);
        for (id, [x, y, w, h]) in controls() {
            unsafe {
                let control = GetDlgItem(self.hwnd, id);
                if matches!(id, TOPIC_LABEL | TOPIC) {
                    SendMessageW(control, WM_SETFONT, font as WPARAM, 0);
                }
                SetWindowPos(
                    control,
                    null_mut(),
                    scale(x, dpi),
                    scale(y, dpi),
                    scale(w, dpi),
                    scale(h, dpi),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        let old = self.topic_font.replace(font);
        if !old.is_null() {
            unsafe { DeleteObject(old) };
        }
    }

    fn refresh(&self) {
        let model = self.model.borrow();
        unsafe {
            let title = if model.clock.complete() && model.view != View::Focus {
                wide(&format!(
                    "{} – {APP_NAME}",
                    tr("Session complete", "专注已完成")
                ))
            } else {
                wide(APP_NAME)
            };
            SetWindowTextW(self.hwnd, title.as_ptr());
            for (id, _) in controls() {
                let control = GetDlgItem(self.hwnd, id);
                let visible = model.visible(id);
                if matches!(
                    id,
                    ACTION | SOUND_CHOICE | APPS | OPTIONS | ENABLE_USAGE | DAY_TOPIC
                        ..DAY_TOPIC_END
                ) {
                    SetWindowTextW(control, wide(&model.label(id)).as_ptr());
                }
                EnableWindow(control, model.enabled(id).into());
                ShowWindow(control, if visible { SW_SHOWNA } else { SW_HIDE });
            }
            RedrawWindow(
                self.hwnd,
                null(),
                null_mut(),
                RDW_INVALIDATE | RDW_ALLCHILDREN,
            );
        }
    }

    fn control_text(&self, id: i32) -> String {
        unsafe {
            let control = GetDlgItem(self.hwnd, id);
            let size = GetWindowTextLengthW(control) + 1;
            let mut text = vec![0; size as usize];
            let len = GetWindowTextW(control, text.as_mut_ptr(), size);
            String::from_utf16_lossy(&text[..len as usize])
        }
    }

    fn chart_at(&self, point: POINT) -> Option<RECT> {
        let rect = scaled_rect(self.model.borrow().usage_chart()?, self.dpi.get());
        (unsafe { PtInRect(&rect, point) } != 0).then_some(rect)
    }

    fn activate(&self, control: HWND) {
        unsafe {
            let button = if control == GetDlgItem(self.hwnd, TOPIC) {
                let action = GetDlgItem(self.hwnd, ACTION);
                SetFocus(action);
                action
            } else {
                control
            };
            SendMessageW(button, BM_CLICK, 0, 0);
        }
    }

    fn alert(&self, text: &str) {
        unsafe {
            MessageBoxW(
                self.hwnd,
                wide(text).as_ptr(),
                wide(APP_NAME).as_ptr(),
                MB_OK | MB_ICONWARNING,
            );
        }
    }

    fn update(&self, command: Option<i32>) {
        if command == Some(USAGE)
            || (self.model.borrow().view == View::Usage
                && matches!(command, Some(DAY | WEEK | MONTH | PREVIOUS | NEXT)))
        {
            self.checkpoint();
        }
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
        } else if command == Some(OPTIONS) && self.model.borrow().visible(OPTIONS) {
            self.usage_menu(false);
        } else if command == Some(ENABLE_USAGE) && self.model.borrow().visible(ENABLE_USAGE) {
            self.set_tracking(Tracking::On);
        } else if let Some(id @ DAY_TOPIC..DAY_TOPIC_END) = command {
            if !self.model.borrow().visible(id) {
                return;
            }
            unsafe {
                MessageBoxW(
                    self.hwnd,
                    wide(&self.control_text(id)).as_ptr(),
                    wide(tr("Focus topic", "专注主题")).as_ptr(),
                    MB_OK,
                );
            }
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
        let topic = if command == Some(ACTION) {
            self.control_text(TOPIC)
        } else {
            String::new()
        };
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
            if model.view == View::History && model.details.is_none() {
                model.date = session.end.date();
                model.reload();
            }
        }
        if let Some(id) = command {
            // A click on Cancel at the deadline must not start a second session.
            if (SESSION..SESSION_END).contains(&id) && model.visible(id) {
                let session = &model.report.entries[model.session_index(id - SESSION)];
                match apps::Details::load(session, &model.path) {
                    Ok(details) => model.details = Some(details),
                    Err(_) => {
                        warning = Some(tr("Could not read app activity.", "无法读取应用使用记录。"))
                    }
                }
            } else if id != ACTION || finished.is_none() {
                model.command(id, now, &topic);
            }
        }
        let visible = model.view == View::Focus
            && unsafe { IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 };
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
        let started = !was_running && model.clock.running();
        if started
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
        if started {
            unsafe { SetWindowTextW(GetDlgItem(self.hwnd, TOPIC), w!("")) };
        }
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
            WM_COMMAND if (wp & 0xffff) as i32 == TOPIC => {
                if matches!((wp >> 16) as u32, EN_SETFOCUS | EN_KILLFOCUS) {
                    InvalidateRect(hwnd, null(), 0);
                }
            }
            WM_COMMAND if wp >> 16 == 0 && lp != 0 => window.update(Some((wp & 0xffff) as i32)),
            WM_SETCURSOR if wp as HWND == hwnd && lp as u16 == HTCLIENT as u16 => {
                let mut point = POINT::default();
                if GetCursorPos(&mut point) != 0
                    && ScreenToClient(hwnd, &mut point) != 0
                    && window.chart_at(point).is_some()
                {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return 1;
                }
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_LBUTTONDOWN => {
                // The edit control is inset; clicks on its padding should focus it too.
                let edit = GetDlgItem(hwnd, TOPIC);
                let point = POINT {
                    x: lp as i16 as i32,
                    y: (lp >> 16) as i16 as i32,
                };
                if IsWindowVisible(edit) != 0
                    && PtInRect(&scaled_rect(TOPIC_FRAME, window.dpi.get()), point) != 0
                {
                    SetFocus(edit);
                } else if let Some(chart) = window.chart_at(point) {
                    window
                        .model
                        .borrow_mut()
                        .select_chart(point.x - chart.left, chart.right - chart.left);
                    window.refresh();
                } else {
                    return DefWindowProcW(hwnd, msg, wp, lp);
                }
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                return window
                    .colors
                    .get()
                    .control_brush(wp as HDC, msg == WM_CTLCOLOREDIT)
                    as LRESULT;
            }
            WM_TIMER if wp == TIMER => window.update(None),
            WM_TIMER if wp == CHECKPOINT_TIMER => {
                window.checkpoint();
                window.refresh_usage();
            }
            WM_ACTIVATE
                if wp & 0xffff != WA_INACTIVE as usize
                    && window.model.borrow().view == View::Usage =>
            {
                window.checkpoint();
                window.refresh_usage();
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            WM_SIZE => window.update(None),
            WM_WTSSESSION_CHANGE => match wp as u32 {
                WTS_SESSION_LOCK => window.pause(monitor::LOCKED, true),
                WTS_SESSION_UNLOCK => window.pause(monitor::LOCKED, false),
                WTS_REMOTE_DISCONNECT | WTS_CONSOLE_DISCONNECT => {
                    window.pause(monitor::DISCONNECTED, true)
                }
                WTS_REMOTE_CONNECT | WTS_CONSOLE_CONNECT => {
                    window.pause(monitor::DISCONNECTED, false)
                }
                _ => {}
            },
            WM_POWERBROADCAST if wp == PBT_APMSUSPEND as usize => {
                window.pause(monitor::ASLEEP, true);
                return 1;
            }
            WM_POWERBROADCAST if wp == PBT_APMRESUMEAUTOMATIC as usize => {
                window.pause(monitor::ASLEEP, false);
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
            WM_CLOSE if window.model.borrow().settings.background => {
                ShowWindow(
                    hwnd,
                    if window.tray_available.get() {
                        SW_HIDE
                    } else {
                        SW_MINIMIZE
                    },
                );
                window.update(None);
            }
            WM_CLOSE => window.exit(),
            tray::CALLBACK => window.tray_event(lp as u32 & 0xffff),
            _ if msg != 0
                && msg == window.taskbar_created
                && window.model.borrow().settings.background =>
            {
                window.sync_tray();
            }
            notify::ACTIVATED => window.restore(),
            notify::FAILED => window.notification_failed(notify::unavailable()),
            sound::FAILED if wp != 0 => {
                window.alert(tr("Could not play the preview.", "无法试听。"))
            }
            sound::FAILED => {
                window.notification_failed(tr("Could not play sound", "无法播放提示音"))
            }
            WM_ENDSESSION if wp != 0 => {
                let _ = monitor::flush_usage(true);
                if window.tray_available.replace(false) {
                    tray::remove(hwnd);
                }
            }
            WM_DESTROY => {
                monitor::stop();
                if monitor::flush_usage(true).is_err() {
                    window.alert(tr(
                        "Could not save the last app visits.",
                        "无法保存最近的应用使用记录。",
                    ));
                }
                if window.tray_available.replace(false) {
                    tray::remove(hwnd);
                }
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
        let path = std::env::var_os("LOCALAPPDATA")
            .map(|base| PathBuf::from(base).join("FocusClock").join("sessions.csv"));
        let instance = path
            .as_deref()
            .and_then(|path| background::instance(path).ok());
        if instance.is_none() {
            let existing = FindWindowW(WINDOW_CLASS, null());
            if !existing.is_null() {
                PostMessageW(existing, notify::ACTIVATED, 0, 0);
                return;
            }
        }
        let window = path
            .filter(|_| instance.is_some())
            .and_then(|path| Window::create(path, notify::Sender::register().ok()));
        let Some(window) = window else {
            MessageBoxW(
                null_mut(),
                wide(tr("Could not open the app.", "无法打开应用。")).as_ptr(),
                wide(APP_NAME).as_ptr(),
                MB_OK | MB_ICONERROR,
            );
            return;
        };
        ShowWindow(window.hwnd, SW_SHOW);
        SetFocus(GetDlgItem(window.hwnd, ACTION));
        window.initialize_background();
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
                    window.activate(msg.hwnd);
                }
            } else if IsDialogMessageW(window.hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
