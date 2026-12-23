use super::*;
use windows_sys::Win32::UI::Shell::*;

pub(super) const CALLBACK: u32 = WM_APP + 4;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;
const OPEN: i32 = 1;
const TOGGLE: i32 = 2;
const DISABLE: i32 = 3;
const BACKGROUND: i32 = 4;
const EXIT: i32 = 5;

fn icon(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    }
}

pub(super) fn remove(hwnd: HWND) {
    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon(hwnd)) };
}

pub(super) fn show(hwnd: HWND, tracking: Tracking, installed: bool) -> std::io::Result<()> {
    let mut data = icon(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = CALLBACK;
    data.hIcon = unsafe {
        let dpi = GetDpiForWindow(hwnd);
        LoadImageW(
            GetModuleHandleW(null()),
            APP_ICON,
            IMAGE_ICON,
            GetSystemMetricsForDpi(SM_CXSMICON, dpi),
            GetSystemMetricsForDpi(SM_CYSMICON, dpi),
            LR_SHARED,
        )
    };
    if data.hIcon.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let tip = match tracking {
        Tracking::Off => APP_NAME.to_owned(),
        Tracking::On => format!(
            "{APP_NAME} – {}",
            tr("Tracking app usage", "正在记录应用使用情况")
        ),
        Tracking::Paused => format!(
            "{APP_NAME} – {}",
            tr("App tracking paused", "已暂停应用使用记录")
        ),
    };
    let tip = wide(&tip);
    data.szTip[..tip.len()].copy_from_slice(&tip);
    unsafe {
        if installed && Shell_NotifyIconW(NIM_MODIFY, &data) != 0 {
            return Ok(());
        }
        if Shell_NotifyIconW(NIM_ADD, &data) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
            let error = std::io::Error::last_os_error();
            remove(hwnd);
            return Err(error);
        }
    }
    Ok(())
}

impl Window {
    pub(super) fn tray_event(&self, event: u32) {
        if !self.tray_available.get() {
            return;
        }
        match event {
            NIN_SELECT | NIN_KEYSELECT => self.restore(),
            WM_CONTEXTMENU => self.usage_menu(true),
            _ => {}
        }
    }

    pub(super) fn usage_menu(&self, tray: bool) {
        let settings = self.model.borrow().settings;
        let Some(menu) = apps::Menu::new() else {
            return;
        };
        if tray {
            menu.item(
                OPEN as usize,
                &format!("{} {APP_NAME}", tr("Open", "打开")),
                false,
            );
            menu.separator();
        }
        let label = match settings.tracking {
            Tracking::Off => tr("Enable all-day tracking", "开启全天应用记录"),
            Tracking::On => tr("Pause all-day tracking", "暂停全天应用记录"),
            Tracking::Paused => tr("Resume all-day tracking", "继续全天应用记录"),
        };
        menu.item(TOGGLE as usize, label, false);
        if tray {
            menu.separator();
            menu.item(EXIT as usize, tr("Exit", "退出"), false);
        } else {
            if settings.tracking != Tracking::Off {
                menu.item(
                    DISABLE as usize,
                    tr("Turn off all-day tracking", "关闭全天应用记录"),
                    false,
                );
            }
            menu.separator();
            menu.background(BACKGROUND as usize, settings.background);
            if settings.background && !self.tray_available.get() {
                menu.item(EXIT as usize, tr("Exit", "退出"), false);
            }
        }
        let choice = unsafe {
            let mut point = POINT::default();
            if tray {
                GetCursorPos(&mut point);
                SetForegroundWindow(self.hwnd);
            } else {
                let mut rect = RECT::default();
                GetWindowRect(GetDlgItem(self.hwnd, OPTIONS), &mut rect);
                point = POINT {
                    x: rect.right,
                    y: rect.bottom,
                };
            }
            let choice = TrackPopupMenuEx(
                menu.0,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_RIGHTALIGN,
                point.x,
                point.y,
                self.hwnd,
                null(),
            );
            if tray {
                PostMessageW(self.hwnd, WM_NULL, 0, 0);
                Shell_NotifyIconW(NIM_SETFOCUS, &icon(self.hwnd));
            }
            choice
        };
        match choice {
            OPEN => self.restore(),
            TOGGLE if settings.tracking == Tracking::On => self.set_tracking(Tracking::Paused),
            TOGGLE => self.set_tracking(Tracking::On),
            DISABLE => self.set_tracking(Tracking::Off),
            BACKGROUND => self.set_background(!settings.background),
            EXIT => self.exit(),
            _ => {}
        }
    }
}
