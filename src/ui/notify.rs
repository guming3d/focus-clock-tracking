use super::{tr, wide, zh};
use std::cell::RefCell;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize},
    core::{HRESULT, HSTRING, Result},
};
use windows_sys::{
    Win32::{
        Foundation::{ERROR_NOT_FOUND, HWND},
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW},
        UI::{Shell::SetCurrentProcessExplicitAppUserModelID, WindowsAndMessaging::*},
    },
    core::w,
};

const APP_ID: &str = "FocusClock.Desktop";
pub const ACTIVATED: u32 = WM_APP + 1;
pub const FAILED: u32 = WM_APP + 2;

pub struct Sender {
    active: RefCell<Option<ToastNotification>>,
}

impl Sender {
    pub fn register() -> Result<Self> {
        let key = wide(&format!(r"Software\Classes\AppUserModelId\{APP_ID}"));
        let name = wide(tr("Focus Clock", "专注时钟"));
        unsafe {
            // Register only the sender identity, never the user's notification preferences.
            let status = RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                w!("DisplayName"),
                REG_SZ,
                name.as_ptr().cast(),
                size_of_val(name.as_slice()) as u32,
            );
            HRESULT::from_win32(status).ok()?;
            HRESULT(SetCurrentProcessExplicitAppUserModelID(
                wide(APP_ID).as_ptr(),
            ))
            .ok()?;
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        Ok(Self {
            active: RefCell::new(None),
        })
    }

    fn completed(
        &self,
        hwnd: HWND,
        minutes: u8,
        sound: Option<&str>,
    ) -> Result<NotificationSetting> {
        let message = if zh() {
            format!("已专注 {minutes} 分钟，休息一下吧。")
        } else {
            format!("You focused for {minutes} minutes. Time for a break.")
        };
        // WinRT callbacks can run on another thread. Only touch the window on its UI thread.
        let target = hwnd as usize;
        self.send(
            tr("Focus session complete", "专注已完成"),
            &message,
            sound,
            move |event| {
                unsafe { PostMessageW(target as HWND, event, 0, 0) };
            },
        )
    }

    fn send(
        &self,
        title: &str,
        message: &str,
        sound: Option<&str>,
        on_event: impl Fn(u32) + Copy + Send + 'static,
    ) -> Result<NotificationSetting> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP_ID))?;
        if let Some(setting) = blocked_setting(notifier.Setting())? {
            return Ok(setting);
        }
        let toast = make_toast(title, message, sound)?;
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            on_event(ACTIVATED);
            Ok(())
        }))?;
        toast.Failed(&TypedEventHandler::new(move |_, _| {
            on_event(FAILED);
            Ok(())
        }))?;
        notifier.Show(&toast)?;
        self.active.replace(Some(toast));
        Ok(NotificationSetting::Enabled)
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.active.get_mut().take();
        unsafe { RoUninitialize() };
    }
}

fn blocked_setting(setting: Result<NotificationSetting>) -> Result<Option<NotificationSetting>> {
    match setting {
        Ok(NotificationSetting::Enabled) => Ok(None),
        Ok(blocked) => Ok(Some(blocked)),
        // Unpackaged senders may not have a settings entry until their first Show.
        Err(e) if e.code() == HRESULT::from_win32(ERROR_NOT_FOUND) => Ok(None),
        Err(e) => Err(e),
    }
}

fn make_toast(title: &str, message: &str, sound: Option<&str>) -> Result<ToastNotification> {
    let xml = XmlDocument::new()?;
    let audio = match sound {
        Some(event) => format!(r#"<audio src="ms-winsoundevent:{event}" loop="false"/>"#),
        None => r#"<audio silent="true"/>"#.into(),
    };
    // Windows localizes the system Dismiss button and handles it without opening the clock.
    xml.LoadXml(&HSTRING::from(format!(
        r#"<toast scenario="alarm">
            <visual><binding template="ToastGeneric"><text/><text/></binding></visual>
            {audio}
            <actions><action activationType="system" arguments="dismiss" content=""/></actions>
        </toast>"#,
    )))?;
    let lines = xml.GetElementsByTagName(&HSTRING::from("text"))?;
    for (i, text) in [title, message].iter().enumerate() {
        lines.Item(i as u32)?.SetInnerText(&HSTRING::from(*text))?;
    }
    ToastNotification::CreateToastNotification(&xml)
}

pub fn show(
    sender: Option<&Sender>,
    hwnd: HWND,
    minutes: u8,
    sound: Option<&str>,
) -> Option<&'static str> {
    let result = sender.map(|s| s.completed(hwnd, minutes, sound));
    unsafe {
        if GetForegroundWindow() != hwnd {
            FlashWindowEx(&FLASHWINFO {
                cbSize: size_of::<FLASHWINFO>() as u32,
                hwnd,
                dwFlags: FLASHW_TRAY,
                uCount: 3,
                dwTimeout: 0,
            });
        }
    }
    match result {
        Some(Ok(NotificationSetting::Enabled)) => None,
        Some(Ok(_)) => Some(tr("Windows notifications are off", "Windows 通知已关闭")),
        _ => Some(unavailable()),
    }
}

pub fn unavailable() -> &'static str {
    tr("Could not send notification", "无法发送通知")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::sound::REMINDER;

    #[test]
    fn first_toast_can_create_settings_but_cannot_override_a_block() {
        let missing = HRESULT::from_win32(ERROR_NOT_FOUND);
        assert_eq!(blocked_setting(Err(missing.into())).unwrap(), None);
        let blocked = NotificationSetting::DisabledByGroupPolicy;
        assert_eq!(blocked_setting(Ok(blocked)).unwrap(), Some(blocked));
        let denied = HRESULT::from_win32(windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED);
        assert_eq!(
            blocked_setting(Err(denied.into())).unwrap_err().code(),
            denied
        );
    }

    #[test]
    fn completion_alarm_preserves_text_chimes_once_and_can_be_dismissed() -> Result<()> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        {
            let toast = make_toast("专注已完成", "Focus & rest <10 min>", Some(REMINDER))?;
            let xml = toast.Content()?;
            let text = xml.GetElementsByTagName(&HSTRING::from("text"))?;
            assert_eq!(text.Item(0)?.InnerText()?, "专注已完成");
            assert_eq!(text.Item(1)?.InnerText()?, "Focus & rest <10 min>");
            assert!(!toast.SuppressPopup()?);
            for path in [
                "/toast[@scenario='alarm']",
                "/toast/audio[@src='ms-winsoundevent:Notification.Reminder' and @loop='false']",
                "/toast/actions/action[@activationType='system' and @arguments='dismiss']",
            ] {
                assert_eq!(
                    xml.SelectNodes(&HSTRING::from(path))?.Length()?,
                    1,
                    "{path}"
                );
            }
            for (sound, path) in [
                (
                    Some("Notification.Looping.Alarm2"),
                    "/toast/audio[@src='ms-winsoundevent:Notification.Looping.Alarm2' and @loop='false']",
                ),
                (
                    None,
                    "/toast[@scenario='alarm']/audio[@silent='true' and not(@src)]",
                ),
            ] {
                let xml = make_toast("Completed", "Take a break", sound)?.Content()?;
                assert_eq!(
                    xml.SelectNodes(&HSTRING::from(path))?.Length()?,
                    1,
                    "{path}"
                );
            }
        }
        unsafe { RoUninitialize() };
        Ok(())
    }

    #[test]
    #[ignore = "Registers the current user's sender and sends one real Windows toast"]
    fn send_test_notification() -> Result<()> {
        use std::{
            ptr::{null, null_mut},
            time::Instant,
        };
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;

        let sender = Sender::register()?;
        let thread = unsafe { GetCurrentThreadId() };
        let mut msg = MSG::default();
        unsafe { PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE) };
        let setting = sender.send(
            tr("Focus Clock test alarm", "专注时钟测试提醒"),
            tr(
                "You should hear one chime. No session was logged.",
                "应响一声提示音。本次测试不会计入专注记录。",
            ),
            Some(REMINDER),
            move |event| unsafe {
                PostThreadMessageW(thread, event, 0, 0);
            },
        )?;
        assert_eq!(setting, NotificationSetting::Enabled);
        println!("Windows accepted a test alarm for {APP_ID}.");
        // Keep the sender alive to process asynchronous failures or activation.
        let start = Instant::now();
        while start.elapsed().as_secs() < 27 {
            unsafe {
                MsgWaitForMultipleObjectsEx(0, null(), 500, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                    match msg.message {
                        FAILED if msg.hwnd.is_null() => {
                            panic!("Windows failed to display the toast")
                        }
                        ACTIVATED if msg.hwnd.is_null() => {
                            println!("Test toast clicked.");
                            return Ok(());
                        }
                        _ => {
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
