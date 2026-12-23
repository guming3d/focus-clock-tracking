use super::*;
use crate::activity::Kind;

fn elapsed(ms: u32) -> String {
    if (1..1000).contains(&ms) {
        return tr("<1 sec", "<1 秒").into();
    }
    format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60)
}

impl Canvas {
    fn activity_color(&self, kind: Kind) -> u32 {
        let c = self.colors;
        if c.muted == c.text {
            return if kind == Kind::Focus {
                c.accent
            } else {
                c.text
            };
        }
        match (kind, c.bg == rgb(0x202020)) {
            (Kind::Focus, false) => rgb(0x218562),
            (Kind::Focus, true) => rgb(0x69d5a9),
            (Kind::Interruption, false) => rgb(0xc27b12),
            (Kind::Interruption, true) => rgb(0xf5be62),
            (Kind::Brief, _) => c.muted,
        }
    }

    pub(super) fn column(&self, x: i32, y: i32, width: i32, text: &str, color: u32, align: u32) {
        self.draw_text(
            self.rect([x, y, width, 22]),
            text,
            CAPTION,
            color,
            align | DT_END_ELLIPSIS,
        );
    }

    pub(super) fn activity(&self, details: &apps::Details) {
        let c = self.colors;
        let session = &details.session;
        let Record { rules, visits } = &details.record;
        let s = &details.summary;
        let (a, b) = (session.start, session.end);
        let range = format!(
            "{:02}:{:02} – {:02}:{:02}",
            a.hour(),
            a.minute(),
            b.hour(),
            b.minute()
        );
        self.center(54, 32, &range, LABEL, c.text);
        let duration = format!("{} {}", session.minutes, tr("min", "分钟"));
        self.column(272, 59, 88, &duration, c.muted, DT_RIGHT);
        if visits.is_empty() {
            self.center(
                132,
                32,
                tr("No app activity recorded", "未记录到应用使用情况"),
                BODY,
                c.muted,
            );
            return;
        }
        for (x, y, label, value) in [
            (24, 88, tr("Switches", "应用切换"), s.switches.to_string()),
            (
                200,
                88,
                tr("Interruptions", "专注中断"),
                s.interruptions.to_string(),
            ),
            (
                24,
                113,
                tr("Distracted", "分心时长"),
                elapsed(s.distracted_ms),
            ),
            (
                200,
                113,
                tr("Longest focus", "最长连续专注"),
                elapsed(s.longest_ms),
            ),
        ] {
            self.column(x, y, 100, label, c.muted, DT_LEFT);
            self.draw_text(
                self.rect([x + 102, y, 58, 22]),
                &value,
                LABEL,
                c.text,
                DT_RIGHT,
            );
        }

        let position = |ms: u32, width: u32| (width * ms / session.duration_ms()) as i32;
        self.fill(self.rect([24, 144, 336, 12]), c.line);
        for (v, &kind) in visits.iter().zip(&s.kinds) {
            let x = position(v.start_ms, 336);
            let width = (position(v.end_ms, 336) - x).max(1);
            self.fill(
                self.rect([24 + x, 144, width, 12]),
                self.activity_color(kind),
            );
        }
        for (x, kind, label) in [
            (24, Kind::Focus, tr("Focus", "专注")),
            (111, Kind::Interruption, tr("Interruption", "中断")),
            (229, Kind::Brief, tr("Brief", "短暂切换")),
        ] {
            self.fill(self.rect([x, 168, 8, 8]), self.activity_color(kind));
            self.column(x + 13, 161, 96, label, c.muted, DT_LEFT);
        }
        self.fill(self.rect([298, 168, 8, 8]), c.line);
        self.column(311, 161, 49, tr("Gap", "未记录"), c.muted, DT_LEFT);

        let first = details.page * apps::ROWS;
        if details.timeline {
            self.column(24, 223, 66, tr("Start", "开始"), c.muted, DT_LEFT);
            self.column(96, 223, 110, tr("Application", "应用"), c.muted, DT_LEFT);
            self.column(290, 223, 70, tr("Duration", "停留时长"), c.muted, DT_RIGHT);
            for (i, v) in visits.iter().skip(first).take(apps::ROWS).enumerate() {
                let y = 249 + i as i32 * 31;
                let at = a + Duration::milliseconds(i64::from(v.start_ms));
                let start = format!("{:02}:{:02}:{:02}", at.hour(), at.minute(), at.second());
                self.column(24, y, 66, &start, c.muted, DT_LEFT);
                self.column(96, y, 112, &apps::name(&v.app), c.text, DT_LEFT);
                let x = position(v.start_ms, 80);
                let width = (position(v.end_ms, 80) - x).max(1);
                self.fill(self.rect([216, y + 8, 80, 6]), c.line);
                self.fill(
                    self.rect([216 + x, y + 8, width, 6]),
                    self.activity_color(s.kinds[first + i]),
                );
                self.column(300, y, 60, &elapsed(v.duration()), c.text, DT_RIGHT);
            }
        } else {
            self.column(24, 223, 132, tr("Application", "应用"), c.muted, DT_LEFT);
            self.column(224, 223, 70, tr("Time", "使用时长"), c.muted, DT_RIGHT);
            self.column(302, 223, 58, tr("Visits", "次数"), c.muted, DT_RIGHT);
            let max = s.apps[0].time_ms;
            for (i, app) in s.apps.iter().skip(first).take(apps::ROWS).enumerate() {
                let y = 249 + i as i32 * 31;
                self.column(24, y, 112, &apps::name(&app.app), c.text, DT_LEFT);
                let width = (90 * app.time_ms / max).max(1) as i32;
                let kind = if app.focused {
                    Kind::Focus
                } else {
                    Kind::Brief
                };
                self.fill(self.rect([144, y + 7, width, 8]), self.activity_color(kind));
                if app.interrupted_ms > 0 {
                    let away = (90 * app.interrupted_ms / max).max(1) as i32;
                    self.fill(
                        self.rect([144, y + 7, away, 8]),
                        self.activity_color(Kind::Interruption),
                    );
                }
                self.column(236, y, 58, &elapsed(app.time_ms), c.text, DT_RIGHT);
                self.column(302, y, 58, &app.visits.to_string(), c.text, DT_RIGHT);
            }
        }
        if details.pages() > 1 {
            let page = format!("{} / {}", details.page + 1, details.pages());
            self.center(373, 32, &page, BODY, c.muted);
        }
        let focus = if rules.focus_apps.is_empty() {
            apps::name(&visits[0].app)
        } else {
            rules
                .focus_apps
                .iter()
                .map(|app| apps::name(app))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let label = format!("{}: {focus}", tr("Focus", "专注应用"));
        self.column(24, 405, 216, &label, c.muted, DT_LEFT);
        let limit = format!(
            "{} {} {}",
            tr("Grace:", "宽限时间："),
            rules.threshold_seconds,
            tr("sec", "秒")
        );
        self.column(244, 405, 116, &limit, c.muted, DT_RIGHT);
    }
}
