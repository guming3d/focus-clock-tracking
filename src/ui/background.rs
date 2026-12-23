use super::*;
use std::{fs, io, os::windows::fs::OpenOptionsExt, path::Path};

// Opening the executable again must not create a second writer for today's file.
pub(super) fn instance(history: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(history.parent().unwrap())?;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(history.with_file_name("instance.lock"))
}

impl Window {
    pub(super) fn restore(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
        self.update(None);
        self.refresh_usage();
    }

    pub(super) fn exit(&self) {
        self.update(None);
        let running = self.model.borrow().clock.running();
        unsafe {
            if !running
                || MessageBoxW(
                    self.hwnd,
                    wide(tr(
                        "Cancel the current session and close?",
                        "取消本次专注并关闭？",
                    ))
                    .as_ptr(),
                    wide(APP_NAME).as_ptr(),
                    MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
                ) == IDYES
            {
                DestroyWindow(self.hwnd);
            }
        }
    }

    pub(super) fn sync_tray(&self) {
        let settings = self.model.borrow().settings;
        if !settings.background {
            if self.tray_available.replace(false) {
                tray::remove(self.hwnd);
            }
            return;
        }
        let available = tray::show(self.hwnd, settings.tracking, self.tray_available.get()).is_ok();
        self.tray_available.set(available);
        if available {
            return;
        }
        // Never leave a hidden clock without a way back after Explorer restarts.
        if unsafe { IsWindowVisible(self.hwnd) } == 0 {
            self.restore();
        }
        self.alert(tr(
            "Windows couldn't show the tray icon. Closing the window will minimize it to the taskbar instead.",
            "无法显示系统托盘图标。关闭窗口时，应用将最小化到任务栏。",
        ));
    }

    pub(super) fn set_background(&self, enabled: bool) {
        let mut settings = self.model.borrow().settings;
        settings.background = enabled;
        let saved = settings.save(&self.model.borrow().path);
        if saved.is_err() {
            self.alert(tr(
                "Could not save background settings.",
                "无法保存后台运行设置。",
            ));
            return;
        }
        self.model.borrow_mut().settings = settings;
        self.sync_tray();
    }

    pub(super) fn initialize_background(&self) {
        let settings = self.model.borrow().settings;
        if settings.tracking == Tracking::On {
            if !self.start_usage() {
                self.tracking_failed();
            }
        } else {
            self.maintain_usage();
        }
        self.sync_tray();
    }

    fn maintain_usage(&self) {
        let today = local_now().date();
        self.last_maintenance.set(today);
        let result = usage::Log::maintain(&self.model.borrow().path, today);
        if result.is_err() {
            self.alert(tr(
                "Could not update app usage history.",
                "无法更新应用使用记录。",
            ));
        }
    }

    fn start_usage(&self) -> bool {
        let log = usage::Log::open(&self.model.borrow().path, local_now());
        let Ok(log) = log else { return false };
        if !monitor::start_usage(self.hwnd, log) {
            return false;
        }
        if unsafe { SetTimer(self.hwnd, CHECKPOINT_TIMER, CHECKPOINT_MS, None) } == 0 {
            let _ = monitor::flush_usage(true);
            return false;
        }
        true
    }

    fn tracking_failed(&self) {
        unsafe { KillTimer(self.hwnd, CHECKPOINT_TIMER) };
        self.model.borrow_mut().settings.tracking = Tracking::Paused;
        self.sync_tray();
        self.refresh();
        self.alert(tr(
            "App usage tracking stopped. Check Windows access and available disk space.",
            "应用使用记录已暂停。请检查 Windows 权限和可用磁盘空间。",
        ));
    }

    fn confirm_tracking(&self) -> bool {
        let message = tr(
            "Record foreground app names and usage time while the timer app is open, including outside focus sessions?\n\nSaved only on this PC: up to 90 days of timelines, 12 months of totals and 16 MB in all. No window titles, URLs or keystrokes.",
            "应用运行期间，是否记录前台应用名称和使用时长？非专注时段也会记录。\n\n数据仅保存在本机，最多保留 90 天时间线和 12 个月汇总，总计不超过 16 MB。不记录窗口标题、网址或按键内容。",
        );
        unsafe {
            MessageBoxW(
                self.hwnd,
                wide(message).as_ptr(),
                wide(tr("Enable app usage tracking", "开启应用使用记录")).as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            ) == IDYES
        }
    }

    pub(super) fn set_tracking(&self, tracking: Tracking) {
        let mut settings = self.model.borrow().settings;
        if tracking == settings.tracking {
            return;
        }
        if tracking == Tracking::On {
            if settings.tracking == Tracking::Off && !self.confirm_tracking() {
                return;
            }
            if !self.start_usage() {
                self.alert(tr(
                    "Could not start app usage tracking.",
                    "无法开启应用使用记录。",
                ));
                return;
            }
        } else {
            unsafe { KillTimer(self.hwnd, CHECKPOINT_TIMER) };
            if monitor::flush_usage(true).is_err() {
                self.alert(tr(
                    "Could not save the last app visits.",
                    "无法保存最近的应用使用记录。",
                ));
            }
        }
        settings.tracking = tracking;
        let saved = settings.save(&self.model.borrow().path);
        self.model.borrow_mut().settings = settings;
        self.sync_tray();
        if self.model.borrow().view == View::Usage {
            self.model.borrow_mut().reload();
        }
        self.refresh();
        if saved.is_err() {
            self.alert(tr(
                "This change applies until exit. Could not save tracking preferences.",
                "无法保存记录设置，本次更改仅在退出前有效。",
            ));
        }
    }

    pub(super) fn checkpoint(&self) {
        if self.model.borrow().settings.tracking != Tracking::On {
            if self.last_maintenance.get() != local_now().date() {
                self.maintain_usage();
            }
        } else if monitor::flush_usage(false).is_err() {
            self.tracking_failed();
        }
    }

    pub(super) fn refresh_usage(&self) {
        if self.model.borrow().view == View::Usage
            && unsafe { IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 }
        {
            let mut model = self.model.borrow_mut();
            let page = model.page;
            model.reload();
            model.page = page.min(model.pages().1.saturating_sub(1));
            drop(model);
            self.refresh();
        }
    }

    pub(super) fn pause(&self, reason: u8, paused: bool) {
        monitor::pause(reason, paused);
        if paused {
            self.checkpoint();
        }
    }
}
