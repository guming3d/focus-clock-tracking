use super::*;

fn elapsed(ms: u64) -> String {
    let seconds = ms / 1000;
    match seconds {
        0 => tr("<1 sec", "不足 1 秒").into(),
        1..60 => format!("{seconds} {}", tr("sec", "秒")),
        60..3600 => format!(
            "{}{} {:02}{}",
            seconds / 60,
            tr("m", "分"),
            seconds % 60,
            tr("s", "秒")
        ),
        _ => format!(
            "{}{} {:02}{}",
            seconds / 3600,
            tr("h", "时"),
            seconds / 60 % 60,
            tr("m", "分")
        ),
    }
}

impl Canvas {
    fn app_color(&self, rank: usize) -> u32 {
        let c = self.colors;
        if c.muted == c.text || rank == 0 {
            return c.accent;
        }
        let palette = if c.bg == rgb(0x202020) {
            [0x5fc4a5, 0xc6a6fa, 0xf4bf68, 0xef94aa]
        } else {
            [0x168777, 0x8864bc, 0xca8625, 0xc45778]
        };
        palette.get(rank - 1).copied().map(rgb).unwrap_or(c.muted)
    }

    pub(super) fn usage(&self, model: &Model) {
        let c = self.colors;
        let report = &model.usage;
        let start = model.period.start(model.date);
        self.center(111, 34, &date_label(model.period, start), LABEL, c.text);
        if model.read_error {
            self.center(
                234,
                32,
                tr("Could not read app usage.", "无法读取应用使用记录。"),
                BODY,
                c.text,
            );
            return;
        }
        if report.apps.is_empty() {
            self.center(
                200,
                30,
                tr("No app usage recorded", "暂无应用使用记录"),
                LABEL,
                c.text,
            );
            if model.settings.tracking != Tracking::On {
                self.center(
                    232,
                    24,
                    tr(
                        "Save foreground app names and time locally.",
                        "仅在本机记录前台应用名称和使用时长。",
                    ),
                    BODY,
                    c.muted,
                );
            }
            return;
        }
        let total = elapsed(report.days.iter().sum());
        let switches = report.switches;
        let summary = if zh() {
            format!("{total}  ·  切换 {switches} 次")
        } else {
            let noun = if switches == 1 { "switch" } else { "switches" };
            format!("{total}  ·  {switches} {noun}")
        };
        self.center(147, 34, &summary, (18, FW_SEMIBOLD), c.text);
        if model.period == Period::Day {
            if report.visits.is_empty() {
                self.center(
                    227,
                    26,
                    tr("Only app totals retained", "仅保留了各应用的汇总数据"),
                    CAPTION,
                    c.muted,
                );
            } else {
                self.fill(self.rect(USAGE_TIMELINE), c.line);
                let [left, top, width, height] = USAGE_TIMELINE;
                let position = |ms: u32| (u64::from(ms) * width as u64 / 86_400_000) as i32;
                for visit in &report.visits {
                    let rank = report
                        .apps
                        .iter()
                        .take(5)
                        .position(|a| a.app == visit.app)
                        .unwrap_or(5);
                    let x = position(visit.start_ms);
                    let end = position(visit.end_ms).min(width);
                    self.fill(
                        self.rect([left + x, top, (end - x).max(1), height]),
                        self.app_color(rank),
                    );
                }
                for hour in [0, 6, 12, 18, 24] {
                    self.column(
                        8 + hour * 14,
                        240,
                        32,
                        &format!("{hour:02}"),
                        c.muted,
                        DT_CENTER,
                    );
                }
            }
        } else {
            let n = i32::from(model.period.length(start));
            let max = report.days.iter().copied().max().unwrap().max(1);
            let [left, top, width, height] = USAGE_BARS;
            let bottom = top + height - 1;
            self.fill(self.rect([left, bottom, width, 1]), c.line);
            for i in 0..n {
                let x = left + i * width / n;
                let w = (i + 1) * width / n - i * width / n;
                let ms = report.days[i as usize];
                if ms > 0 {
                    let h = (ms * (height - 1) as u64 / max).max(1) as i32;
                    self.fill(self.rect([x + 2, bottom - h, w - 4, h]), c.accent);
                }
                if model.period == Period::Week {
                    self.column(x, 238, w, weekdays()[i as usize], c.muted, DT_CENTER);
                } else if i % 5 == 0 {
                    self.column(
                        x + w / 2 - 13,
                        238,
                        26,
                        &(i + 1).to_string(),
                        c.muted,
                        DT_CENTER,
                    );
                }
            }
        }
        let first = model.page * PAGE_SIZE;
        if model.timeline {
            self.column(24, 261, 70, tr("Start", "开始"), c.muted, DT_LEFT);
            self.column(114, 261, 138, tr("Application", "应用"), c.muted, DT_LEFT);
            self.column(260, 261, 100, tr("Duration", "停留时长"), c.muted, DT_RIGHT);
            for (i, visit) in report.visits.iter().skip(first).take(PAGE_SIZE).enumerate() {
                let y = 282 + i as i32 * 23;
                let s = visit.start_ms / 1000;
                let at = format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
                let rank = report
                    .apps
                    .iter()
                    .position(|a| a.app == visit.app)
                    .unwrap_or(5);
                self.column(24, y, 70, &at, c.muted, DT_LEFT);
                self.fill(self.rect([98, y + 7, 8, 8]), self.app_color(rank));
                self.column(114, y, 138, &apps::name(&visit.app), c.text, DT_LEFT);
                self.column(
                    260,
                    y,
                    100,
                    &elapsed(visit.duration().into()),
                    c.text,
                    DT_RIGHT,
                );
            }
        } else {
            self.column(24, 261, 130, tr("Application", "应用"), c.muted, DT_LEFT);
            self.column(200, 261, 98, tr("Time", "使用时长"), c.muted, DT_RIGHT);
            self.column(302, 261, 58, tr("Visits", "次数"), c.muted, DT_RIGHT);
            let max = report.apps[0].ms.max(1);
            for (i, app) in report.apps.iter().skip(first).take(PAGE_SIZE).enumerate() {
                let y = 282 + i as i32 * 23;
                self.column(24, y, 112, &apps::name(&app.app), c.text, DT_LEFT);
                self.fill(self.rect([144, y + 7, 74, 8]), c.line);
                let width = (74 * app.ms / max).max(1) as i32;
                self.fill(self.rect([144, y + 7, width, 8]), self.app_color(first + i));
                self.column(220, y, 78, &elapsed(app.ms), c.text, DT_RIGHT);
                self.column(302, y, 58, &app.visits.to_string(), c.text, DT_RIGHT);
            }
        }
        let (page, pages) = model.pages();
        if pages > 1 {
            self.center(373, 32, &format!("{} / {pages}", page + 1), BODY, c.muted);
        }
    }
}
