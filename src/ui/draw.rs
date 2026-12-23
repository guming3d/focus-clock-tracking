mod activity;
mod usage;

use super::*;
use time::Duration;
use windows_sys::Win32::{
    Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
    System::Registry::*,
    UI::{Accessibility::*, Controls::*},
};

#[derive(Clone, Copy)]
pub(super) struct Colors {
    bg: u32,
    text: u32,
    muted: u32,
    line: u32,
    surface: u32,
    accent: u32,
    on_accent: u32,
    tint: u32,
}

const fn rgb(hex: u32) -> u32 {
    hex.swap_bytes() >> 8
}

impl Colors {
    pub(super) fn control_brush(self, dc: HDC, edit: bool) -> HBRUSH {
        let background = if edit { self.surface } else { self.bg };
        unsafe {
            SetTextColor(dc, if edit { self.text } else { self.muted });
            SetBkColor(dc, background);
            SetDCBrushColor(dc, background);
            GetStockObject(DC_BRUSH)
        }
    }

    pub fn system(hwnd: HWND) -> Self {
        unsafe {
            let mut light = 1u32;
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                null_mut(),
                (&raw mut light).cast(),
                &mut 4,
            );
            let mut contrast = HIGHCONTRASTW {
                cbSize: size_of::<HIGHCONTRASTW>() as u32,
                ..Default::default()
            };
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                contrast.cbSize,
                (&raw mut contrast).cast(),
                0,
            );
            let high_contrast = contrast.dwFlags & HCF_HIGHCONTRASTON != 0;
            let dark = i32::from(light == 0 && !high_contrast);
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
                (&raw const dark).cast(),
                4,
            );
            if high_contrast {
                return Self {
                    bg: GetSysColor(COLOR_WINDOW),
                    text: GetSysColor(COLOR_WINDOWTEXT),
                    muted: GetSysColor(COLOR_WINDOWTEXT),
                    line: GetSysColor(COLOR_WINDOWTEXT),
                    surface: GetSysColor(COLOR_WINDOW),
                    accent: GetSysColor(COLOR_HIGHLIGHT),
                    on_accent: GetSysColor(COLOR_HIGHLIGHTTEXT),
                    tint: GetSysColor(COLOR_WINDOW),
                };
            }
            if dark != 0 {
                Self {
                    bg: rgb(0x202020),
                    text: rgb(0xf5f5f5),
                    muted: rgb(0xbdbdbd),
                    line: rgb(0x505050),
                    surface: rgb(0x303030),
                    accent: rgb(0x75c6ff),
                    on_accent: rgb(0x102431),
                    tint: rgb(0x213e53),
                }
            } else {
                Self {
                    bg: rgb(0xf9f9f9),
                    text: rgb(0x1b1b1b),
                    muted: rgb(0x555b62),
                    line: rgb(0xd5d9de),
                    surface: rgb(0xffffff),
                    accent: rgb(0x0067b8),
                    on_accent: rgb(0xffffff),
                    tint: rgb(0xe2f1ff),
                }
            }
        }
    }
}

type Font = (i32, u32);
const BODY: Font = (14, FW_NORMAL);
const LABEL: Font = (14, FW_SEMIBOLD);
const CAPTION: Font = (13, FW_NORMAL);
const TITLE: Font = (22, FW_SEMIBOLD);
const TIMER_FACE: Font = (92, FW_SEMIBOLD);

fn create_font(dpi: i32, (size, weight): Font, chinese: bool) -> HFONT {
    unsafe {
        CreateFontW(
            -scale(size, dpi),
            0,
            0,
            0,
            weight as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            CLEARTYPE_QUALITY.into(),
            0,
            if chinese {
                w!("Microsoft YaHei UI")
            } else {
                w!("Segoe UI")
            },
        )
    }
}

pub(super) fn topic_font(dpi: i32) -> HFONT {
    create_font(dpi, BODY, zh())
}

struct Canvas {
    dc: HDC,
    dpi: i32,
    colors: Colors,
}

impl Canvas {
    fn new(window: &Window, dc: HDC) -> Self {
        unsafe { SetBkMode(dc, TRANSPARENT as i32) };
        Self {
            dc,
            dpi: window.dpi.get(),
            colors: window.colors.get(),
        }
    }

    fn rect(&self, bounds: [i32; 4]) -> RECT {
        scaled_rect(bounds, self.dpi)
    }

    fn fill(&self, rect: RECT, color: u32) {
        unsafe {
            SetDCBrushColor(self.dc, color);
            FillRect(self.dc, &rect, GetStockObject(DC_BRUSH));
        }
    }

    fn frame(&self, rect: RECT, fill: u32, border: u32) {
        let corner = scale(9, self.dpi);
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_PEN));
            SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SetDCPenColor(self.dc, border);
            SetDCBrushColor(self.dc, fill);
            RoundRect(
                self.dc,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                corner,
                corner,
            );
        }
    }

    fn text(&self, rect: RECT, value: &str, font: Font, color: u32) {
        self.draw_text(rect, value, font, color, DT_CENTER);
    }

    fn draw_text(&self, mut rect: RECT, value: &str, font: Font, color: u32, flags: u32) {
        let font = create_font(self.dpi, font, !value.is_ascii() && zh());
        unsafe {
            let previous = SelectObject(self.dc, font);
            SetTextColor(self.dc, color);
            DrawTextW(
                self.dc,
                wide(value).as_ptr(),
                -1,
                &mut rect,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | flags,
            );
            SelectObject(self.dc, previous);
            DeleteObject(font);
        }
    }

    fn center(&self, y: i32, height: i32, text: &str, font: Font, color: u32) {
        self.text(self.rect([0, y, WIDTH, height]), text, font, color);
    }

    fn focus(&self, model: &Model, editing: bool) {
        let clock = &model.clock;
        let c = self.colors;
        let seconds = clock.remaining_ms(ticks()).div_ceil(1000);
        let digits = format!("{:02}:{:02}", seconds / 60, seconds % 60);
        // Equal-width digit cells keep the countdown centered as the numbers change.
        let mut x = 71;
        for digit in digits.chars() {
            let width = if digit == ':' { 26 } else { 54 };
            self.text(
                self.rect([x, 87, width, 120]),
                &digit.to_string(),
                TIMER_FACE,
                c.text,
            );
            x += width;
        }
        if clock.running() {
            let total = u64::from(clock.minutes()) * 60;
            let progress = (256 * (total - seconds) / total) as i32;
            self.fill(self.rect([64, 219, 256, 3]), c.line);
            self.fill(self.rect([64, 219, progress, 3]), c.accent);
            if let Some(topic) = clock.topic() {
                self.draw_text(
                    self.rect([24, 306, 336, 38]),
                    topic,
                    LABEL,
                    c.text,
                    DT_CENTER | DT_END_ELLIPSIS,
                );
            }
            return;
        }
        self.frame(
            self.rect(TOPIC_FRAME),
            c.surface,
            if editing { c.accent } else { c.line },
        );
        if clock.complete() {
            self.center(
                205,
                28,
                tr("Focus session complete", "专注已完成"),
                LABEL,
                c.accent,
            );
            if let Some(issue) = model.notification_issue {
                self.center(232, 20, issue, CAPTION, c.muted);
            }
        }
    }

    fn history(&self, model: &Model) {
        let c = self.colors;
        let report = &model.report;
        let start = model.period.start(model.date);
        self.center(111, 34, &date_label(model.period, start), LABEL, c.text);
        if model.read_error {
            self.center(
                238,
                36,
                tr("Could not read history.", "无法读取专注记录。"),
                BODY,
                c.text,
            );
            return;
        }
        let count = report.total();
        let minutes = report.minutes;
        let summary = if zh() {
            format!("{count} 次专注 · {minutes} 分钟")
        } else {
            let noun = if count == 1 { "session" } else { "sessions" };
            format!("{count} {noun} · {minutes} min")
        };
        self.center(151, 38, &summary, TITLE, c.text);
        if report.skipped {
            self.center(
                407,
                22,
                tr("Some records could not be read.", "部分记录无法读取。"),
                CAPTION,
                c.muted,
            );
        }
        if count == 0 {
            self.center(
                260,
                36,
                tr("No completed sessions", "暂无已完成的专注记录"),
                BODY,
                c.muted,
            );
            return;
        }
        match model.period {
            Period::Day => self.day(report, model.page),
            Period::Week => self.week(report),
            Period::Month => self.month(report, start),
        }
    }

    fn day(&self, report: &Report, page: usize) {
        let c = self.colors;
        let entries = report.entries.iter().skip(page * PAGE_SIZE).take(PAGE_SIZE);
        for (index, session) in entries.enumerate() {
            let y = day_row_y(index as i32);
            let (a, b) = (session.start, session.end);
            let range = format!(
                "{:02}:{:02} – {:02}:{:02}",
                a.hour(),
                a.minute(),
                b.hour(),
                b.minute()
            );
            let time = format!("{range}  ·  {} {}", session.minutes, tr("min", "分钟"));
            self.fill(self.rect([24, y, 336, 1]), c.line);
            let (top, font, color) = if session.topic.is_some() {
                (y + 21, CAPTION, c.muted)
            } else {
                (y + 11, BODY, c.text)
            };
            self.draw_text(self.rect([28, top, 226, 22]), &time, font, color, DT_LEFT);
        }
        let pages = report.entries.len().div_ceil(PAGE_SIZE);
        if pages > 1 {
            self.center(373, 32, &format!("{} / {pages}", page + 1), BODY, c.muted);
        }
    }

    fn week(&self, report: &Report) {
        let c = self.colors;
        let max = *report.counts.iter().max().unwrap_or(&1);
        self.fill(self.rect([24, 356, 336, 1]), c.line);
        for (i, day) in weekdays().iter().enumerate() {
            let x = 24 + 48 * i as i32;
            let count = report.counts[i];
            let height = (120 * count / max) as i32;
            if height > 0 {
                self.fill(self.rect([x + 13, 356 - height, 22, height]), c.accent);
            }
            self.text(
                self.rect([x, 327 - height, 48, 26]),
                &count.to_string(),
                LABEL,
                c.text,
            );
            self.text(self.rect([x, 361, 48, 30]), day, CAPTION, c.muted);
        }
    }

    fn month(&self, report: &Report, start: Date) {
        let c = self.colors;
        for (i, day) in weekdays().iter().enumerate() {
            self.text(
                self.rect([24 + 48 * i as i32, 191, 48, 24]),
                day,
                CAPTION,
                c.muted,
            );
        }
        let first = i32::from(start.weekday().number_days_from_monday());
        for index in 0..i32::from(Period::Month.length(start)) {
            let cell = first + index;
            let x = 24 + 48 * (cell % 7);
            let y = 215 + 32 * (cell / 7);
            let count = report.counts[index as usize];
            self.text(
                self.rect([x, y, 48, 16]),
                &(index + 1).to_string(),
                CAPTION,
                c.muted,
            );
            if count > 0 {
                self.text(
                    self.rect([x, y + 15, 48, 17]),
                    &count.to_string(),
                    LABEL,
                    c.accent,
                );
            }
        }
    }
}

fn weekdays() -> [&'static str; 7] {
    if zh() {
        ["一", "二", "三", "四", "五", "六", "日"]
    } else {
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    }
}

fn date_label(period: Period, start: Date) -> String {
    let end = start + Duration::days(6);
    let (year, month, day) = start.to_calendar_date();
    if zh() {
        let month = month as u8;
        return match period {
            Period::Day => format!("{year}年{month}月{day}日"),
            Period::Week => format!(
                "{year}年{month}月{day}日 – {}月{}日",
                end.month() as u8,
                end.day()
            ),
            Period::Month => format!("{year}年{month}月"),
        };
    }
    let short = |date: Date| format!("{} {}", &date.month().to_string()[..3], date.day());
    match period {
        Period::Day => format!("{month} {day}, {year}"),
        Period::Week if end.year() != year => {
            format!("{}, {year} – {}, {}", short(start), short(end), end.year())
        }
        Period::Week => format!("{} – {}, {year}", short(start), short(end)),
        Period::Month => format!("{month} {year}"),
    }
}

pub(super) fn paint(window: &Window) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(window.hwnd, &mut ps);
        let mut rect = RECT::default();
        GetClientRect(window.hwnd, &mut rect);
        let buffer = CreateCompatibleDC(dc);
        let bitmap = CreateCompatibleBitmap(dc, rect.right, rect.bottom);
        let previous = SelectObject(buffer, bitmap);
        let canvas = Canvas::new(window, buffer);
        canvas.fill(rect, canvas.colors.bg);
        canvas.fill(canvas.rect([0, 48, WIDTH, 1]), canvas.colors.line);
        let model = window.model.borrow();
        if let Some(details) = &model.details {
            canvas.activity(details);
        } else if model.view == View::Usage {
            canvas.usage(&model);
        } else if model.view == View::History {
            canvas.history(&model);
        } else {
            canvas.focus(&model, GetFocus() == GetDlgItem(window.hwnd, TOPIC));
        }
        BitBlt(dc, 0, 0, rect.right, rect.bottom, buffer, 0, 0, SRCCOPY);
        SelectObject(buffer, previous);
        DeleteObject(bitmap);
        DeleteDC(buffer);
        EndPaint(window.hwnd, &ps);
    }
}

pub(super) fn button(window: &Window, item: &DRAWITEMSTRUCT) {
    let id = item.CtlID as i32;
    let dc = item.hDC;
    let rect = item.rcItem;
    let saved = unsafe { SaveDC(dc) };
    let canvas = Canvas::new(window, dc);
    let c = canvas.colors;
    let model = window.model.borrow();
    let selected = model.selected(id);
    let disabled = item.itemState & ODS_DISABLED != 0;
    let pressed = item.itemState & ODS_SELECTED != 0;
    let primary = id == ENABLE_USAGE || (id == ACTION && !model.clock.running());
    let tab = matches!(id, FOCUS | HISTORY | USAGE);
    let arrow = matches!(id, PREVIOUS | NEXT | NEWER | OLDER);
    let day_topic = (DAY_TOPIC..DAY_TOPIC_END).contains(&id);
    canvas.fill(rect, c.bg);
    if tab && selected {
        let inset = scale(12, canvas.dpi);
        canvas.fill(
            RECT {
                left: inset,
                top: rect.bottom - scale(3, canvas.dpi),
                right: rect.right - inset,
                bottom: rect.bottom,
            },
            c.accent,
        );
    } else if !tab
        && !day_topic
        && (!arrow || pressed)
        && (!matches!(id, SOUND | APPS | OPTIONS | BACK | SESSION..SESSION_END)
            || pressed
            || selected)
    {
        let (fill, border) = if primary && !pressed {
            (c.accent, c.accent)
        } else if selected
            || pressed
            || matches!(id, BACK | SESSION..SESSION_END)
            || (id == APPS && model.clock.running() && model.rules.enabled)
        {
            (c.tint, c.accent)
        } else {
            (c.surface, c.line)
        };
        canvas.frame(rect, fill, border);
    }
    let color = if primary && !pressed {
        c.on_accent
    } else if disabled && !selected {
        c.muted
    } else if selected || pressed {
        c.accent
    } else {
        c.text
    };
    if arrow {
        let symbol = if matches!(id, PREVIOUS | NEWER) {
            "‹"
        } else {
            "›"
        };
        canvas.text(rect, symbol, (24, FW_NORMAL), color);
    } else if day_topic {
        let mut label = rect;
        label.left += scale(4, canvas.dpi);
        canvas.draw_text(
            label,
            model.day_topic(id).unwrap_or_default(),
            LABEL,
            c.accent,
            DT_LEFT | DT_END_ELLIPSIS,
        );
    } else if id == SOUND_CHOICE {
        let mut label = rect;
        label.left += scale(12, canvas.dpi);
        label.right -= scale(26, canvas.dpi);
        canvas.draw_text(
            label,
            &model.sound.label,
            BODY,
            color,
            DT_LEFT | DT_END_ELLIPSIS,
        );
        let mut arrow = rect;
        arrow.left = label.right;
        canvas.text(arrow, "▾", BODY, color);
    } else {
        let font = if selected || id == ACTION {
            LABEL
        } else {
            BODY
        };
        canvas.text(rect, &model.label(id), font, color);
    }
    unsafe {
        if item.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
            let mut focus = rect;
            InflateRect(&mut focus, -3, -3);
            DrawFocusRect(dc, &focus);
        }
        RestoreDC(dc, saved);
    }
}
