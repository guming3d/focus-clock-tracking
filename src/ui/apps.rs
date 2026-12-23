use super::*;
use crate::{
    activity::{Record, Rules, Summary, THRESHOLDS},
    history::Session,
};
use std::{io, path::Path};

pub const ROWS: usize = 4;

pub struct Details {
    pub session: Session,
    pub record: Record,
    pub summary: Summary,
    pub timeline: bool,
    pub page: usize,
}

impl Details {
    pub fn load(session: &Session, path: &Path) -> io::Result<Self> {
        let record = session.load_activity(path)?;
        Ok(Self {
            session: session.clone(),
            summary: Summary::calculate(&record.visits, &record.rules),
            record,
            timeline: false,
            page: 0,
        })
    }

    pub fn update_rules(&mut self, path: &Path, rules: Rules) -> io::Result<()> {
        let previous = std::mem::replace(&mut self.record.rules, rules);
        if let Err(error) = self.session.save_activity(path, &self.record) {
            self.record.rules = previous;
            return Err(error);
        }
        self.summary = Summary::calculate(&self.record.visits, &self.record.rules);
        Ok(())
    }

    pub fn pages(&self) -> usize {
        let count = if self.timeline {
            self.record.visits.len()
        } else {
            self.summary.apps.len()
        };
        count.div_ceil(ROWS)
    }
}

pub fn name(app: &str) -> String {
    match app {
        "msedge" => "Edge".into(),
        "ms-teams" | "teams" => "Teams".into(),
        "winword" => "Word".into(),
        "powerpnt" => "PowerPoint".into(),
        "olk" => "Outlook".into(),
        "explorer" => tr("File Explorer", "文件资源管理器").into(),
        _ => {
            let mut chars = app.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        }
    }
}

const ENABLE: usize = 1;
const GROUP: usize = 2;
const FIRST: usize = 3;
const BACKGROUND: usize = 4;
const THRESHOLD: usize = 10;
const APP: usize = 100;

pub(super) struct Menu(pub(super) HMENU);

impl Menu {
    pub(super) fn new() -> Option<Self> {
        let menu = unsafe { CreatePopupMenu() };
        (!menu.is_null()).then_some(Self(menu))
    }

    pub(super) fn item(&self, id: usize, label: &str, checked: bool) {
        let flags = if checked { MF_CHECKED } else { MF_STRING };
        unsafe { AppendMenuW(self.0, flags, id, wide(&label.replace('&', "&&")).as_ptr()) };
    }

    pub(super) fn separator(&self) {
        unsafe { AppendMenuW(self.0, MF_SEPARATOR, 0, null()) };
    }

    pub(super) fn background(&self, id: usize, checked: bool) {
        self.item(
            id,
            tr(
                "Run in background (close to tray)",
                "后台运行（关闭时最小化到系统托盘）",
            ),
            checked,
        );
    }

    fn submenu(&self, label: &str, child: Self) {
        if unsafe { AppendMenuW(self.0, MF_POPUP, child.0 as usize, wide(label).as_ptr()) } != 0 {
            // DestroyMenu on the parent also destroys its attached submenus.
            std::mem::forget(child);
        }
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        unsafe { DestroyMenu(self.0) };
    }
}

enum Choice {
    Rules(Rules),
    Background,
}

fn pick(
    hwnd: HWND,
    mut rules: Rules,
    running: bool,
    review: bool,
    background: bool,
    apps: Vec<String>,
) -> Option<Choice> {
    let menu = Menu::new()?;
    let focus = Menu::new()?;
    let durations = Menu::new()?;
    if !review {
        menu.item(
            ENABLE,
            tr("Track apps during focus", "专注时记录应用使用情况"),
            rules.enabled,
        );
        if running {
            unsafe { EnableMenuItem(menu.0, ENABLE as u32, MF_BYCOMMAND | MF_GRAYED) };
        }
    }
    focus.item(
        FIRST,
        tr("First app in each session", "每次专注时使用的首个应用"),
        rules.focus_apps.is_empty(),
    );
    if !apps.is_empty() {
        focus.separator();
    }
    for (i, app) in apps.iter().enumerate() {
        focus.item(APP + i, &name(app), rules.focus_apps.contains(app));
    }
    let label = if review {
        tr("Focus apps for this session", "本次专注应用")
    } else {
        tr("Focus apps", "专注应用")
    };
    menu.submenu(label, focus);
    for (i, seconds) in THRESHOLDS.iter().enumerate() {
        let label = format!("{seconds} {}", tr("sec", "秒"));
        durations.item(THRESHOLD + i, &label, *seconds == rules.threshold_seconds);
    }
    menu.submenu(
        tr("Ignore interruptions up to", "忽略不超过以下时长的中断"),
        durations,
    );
    menu.item(
        GROUP,
        tr("Group consecutive interruptions", "合并连续中断"),
        rules.group_interruptions,
    );
    if !review {
        menu.separator();
        menu.background(BACKGROUND, background);
    }
    let choice = unsafe {
        let mut rect = RECT::default();
        GetWindowRect(GetDlgItem(hwnd, APPS), &mut rect);
        TrackPopupMenuEx(
            menu.0,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTALIGN,
            rect.right,
            rect.bottom,
            hwnd,
            null(),
        ) as usize
    };
    match choice {
        ENABLE if !running && !review => rules.enabled = !rules.enabled,
        FIRST => rules.focus_apps.clear(),
        BACKGROUND if !review => return Some(Choice::Background),
        GROUP => rules.group_interruptions = !rules.group_interruptions,
        THRESHOLD..APP => rules.threshold_seconds = *THRESHOLDS.get(choice - THRESHOLD)?,
        APP.. => {
            let app = apps.get(choice - APP)?;
            if !rules.focus_apps.remove(app) {
                rules.focus_apps.insert(app.clone());
            }
        }
        _ => return None,
    }
    Some(Choice::Rules(rules))
}

impl Window {
    pub(super) fn app_settings(&self) {
        let (rules, running, recorded, background) = {
            let model = self.model.borrow();
            if !model.visible(APPS) {
                return;
            }
            let recorded = model.details.as_ref().map(|details| {
                details
                    .summary
                    .apps
                    .iter()
                    .map(|app| app.app.clone())
                    .collect()
            });
            let rules = model
                .details
                .as_ref()
                .map_or(&model.rules, |d| &d.record.rules);
            (
                rules.clone(),
                model.clock.running(),
                recorded,
                model.settings.background,
            )
        };
        let review = recorded.is_some();
        let mut apps = recorded.unwrap_or_else(monitor::candidates);
        apps.extend(rules.focus_apps.iter().cloned());
        // Do not hold the model borrow across the menu's nested message loop.
        let choice = pick(
            self.hwnd,
            rules,
            running,
            review,
            background,
            apps.into_iter().collect(),
        );
        if let Some(Choice::Rules(rules)) = choice {
            let mut model = self.model.borrow_mut();
            let path = model.path.clone();
            let result = if let Some(details) = &mut model.details {
                details.update_rules(&path, rules)
            } else {
                rules.save(&path).map(|_| model.rules = rules)
            };
            if result.is_err() {
                drop(model);
                self.alert(tr("Could not save app settings.", "无法保存应用设置。"));
                return;
            }
            drop(model);
            self.refresh();
        } else if matches!(choice, Some(Choice::Background)) {
            self.set_background(!background);
        }
    }
}
