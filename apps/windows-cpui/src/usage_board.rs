//! Usage is read on demand. Keep the aggregations off the frame path until a filter changes.
use crate::{Conversation, application::Pending, assets};
use arco_proto::rpc::{UsageSummary, UsageTokens};
use cpui::{Color, Rect, Ui};
use serde_json::json;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const TODAY: usize = 365;
const COLORS: [u32; 6] = [0x3478da, 0x835ac7, 0x009d9a, 0xf09a43, 0xd3608c, 0x659254];

fn midnight(ts: i64) -> i64 {
    #[cfg(windows)]
    if let Some(local) = crate::tool_log::local_time(ts) {
        let minutes = i64::from(local.wHour) * 60 + i64::from(local.wMinute);
        let guess = ts.div_euclid(60_000) * 60_000 - minutes * 60_000;
        // The offset may have changed between local midnight and now.
        if let Some(t) = crate::tool_log::local_time(guess) {
            let m = i64::from(t.wHour) * 60 + i64::from(t.wMinute);
            return guess - (if m > 720 { m - 1440 } else { m }) * 60_000;
        }
        return guess;
    }
    ts.div_euclid(DAY) * DAY
}

fn bounds(ts: i64) -> Vec<i64> {
    let today = midnight(ts);
    let mut days = vec![today];
    for _ in 1..TODAY {
        days.push(midnight(*days.last().unwrap() - 12 * HOUR));
    }
    days.push(0);
    days.reverse();
    let tomorrow = midnight(today + 36 * HOUR);
    let mut hour = today + HOUR;
    while hour < tomorrow {
        days.push(hour);
        hour += HOUR;
    }
    days.push(tomorrow);
    days
}

fn short(n: u64, zh: bool) -> String {
    let (scale, suffix) = match (zh, n) {
        (true, 100_000_000..) => (1e8, "亿"),
        (true, 10_000..) => (1e4, "万"),
        (false, 1_000_000_000..) => (1e9, "B"),
        (false, 1_000_000..) => (1e6, "M"),
        (false, 1_000..) => (1e3, "K"),
        _ => return n.to_string(),
    };
    format!("{:.1}{suffix}", n as f64 / scale)
}

#[derive(Default)]
pub(crate) struct Board {
    pub open: bool,
    popup: bool,
    remaining: bool,
    ticket: u64,
    busy: bool,
    due: Option<Instant>,
    error: Option<String>,
    data: Option<UsageSummary>,
    range: usize,
    group: usize,
    filter: String,
    summary: Summary,
}

#[derive(Default)]
struct Summary {
    today: u64,
    total: UsageTokens,
    days: Vec<u64>,
    series: Vec<u64>,
    groups: Vec<(String, u64)>,
    priced: u64,
    cost: f64,
}

fn total(t: &UsageTokens) -> u64 {
    t.input.saturating_add(t.output)
}

// USD per million tokens, based on Magpie's published Claude model descriptors.
// No estimate for unknown models. The ledger does not split cache writes from input.
fn rates(model: &str) -> Option<(f64, f64, f64)> {
    let id = model.rsplit('/').next()?;
    match id.strip_suffix("-latest").unwrap_or(id) {
        "claude-opus-5-6" | "claude-opus-5-5" => Some((4., 0.2, 20.)),
        "claude-sonnet-5-6" => Some((2., 0.1, 10.)),
        "claude-fable-5-2" => Some((8., 0.2, 40.)),
        _ => None,
    }
}
impl Board {
    pub fn received(&mut self, ticket: u64, result: Result<UsageSummary, String>) {
        if ticket != self.ticket {
            return;
        }
        self.busy = false;
        match result {
            Ok(data) => {
                self.due = Some(
                    Instant::now()
                        + Duration::from_secs(if data.reading.is_some() { 2 } else { 60 }),
                );
                self.data = Some(data);
                self.error = None;
                self.rebuild();
            }
            Err(e) => {
                self.error = Some(e);
                self.due = None;
            }
        }
    }
    fn rebuild(&mut self) {
        let Some(data) = &self.data else { return };
        let days = [1usize, 7, 30, 90, 365, 366][self.range];
        let start = TODAY + 1 - days;
        let mut result = Summary {
            days: vec![0; TODAY],
            series: vec![0; if days == 1 { 24 } else { days }],
            ..Default::default()
        };
        let mut groups = BTreeMap::<String, u64>::new();
        for row in &data.rows {
            if !self.filter.is_empty() && self.filter != row.agent_id {
                continue;
            }
            let at = row.period as usize;
            let day = at.min(TODAY);
            let t = &row.tokens;
            let n = total(t);
            if day > 0 {
                result.days[day - 1] += n;
            }
            if day == TODAY {
                result.today += n;
            }
            if day < start {
                continue;
            }
            let bucket = if days == 1 { at - TODAY } else { day - start };
            if bucket >= result.series.len() {
                result.series.resize(bucket + 1, 0);
            }
            result.series[bucket] += n;
            let sum = &mut result.total;
            sum.input += t.input;
            sum.cached_input += t.cached_input;
            sum.output += t.output;
            sum.requests += t.requests;
            sum.turns += t.turns;
            sum.reasoning += t.reasoning;
            let model = row.model.as_deref().unwrap_or("—");
            if let Some((input, cache, output)) = rates(model) {
                result.priced += n;
                result.cost += (t.input.saturating_sub(t.cached_input) as f64 * input
                    + t.cached_input as f64 * cache
                    + t.output as f64 * output)
                    / 1e6;
            }
            if self.group == 3 {
                for (kind, value) in [
                    ("Input", t.input.saturating_sub(t.cached_input)),
                    ("Cache", t.cached_input),
                    ("Output", t.output),
                ] {
                    *groups.entry(kind.into()).or_default() += value;
                }
            } else {
                let key = match self.group {
                    1 => row.cwd.as_deref().unwrap_or("—"),
                    2 => &row.agent_id,
                    _ => model,
                };
                *groups.entry(key.to_owned()).or_default() += n;
            }
        }
        result.groups = groups.into_iter().filter(|(_, n)| *n > 0).collect();
        result.groups.sort_by_key(|(_, v)| std::cmp::Reverse(*v));
        self.summary = result;
    }
}

fn ring(ui: &mut Ui<'_>, side: f32, slices: &[(f64, Color)]) {
    let track = ui.theme().foreground.alpha(0.10);
    ui.canvas(side, side).pointer_events_none().paint(|p| {
        let (w, h) = p.size();
        let center = (w / 2., h / 2.);
        let stroke = (side * 0.125).max(2.5);
        let r = (w.min(h) - stroke) / 2.;
        p.circle(center, r, stroke, track);
        let mut at = 0.;
        let point = |t: f64| {
            let a = t as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            (center.0 + r * a.cos(), center.1 + r * a.sin())
        };
        for &(share, color) in slices {
            let end = (at + share.clamp(0., 1.)).min(1.);
            let steps = ((end - at) * 128.).ceil() as usize;
            for i in 0..steps {
                let a = at + (end - at) * i as f64 / steps as f64;
                let b = at + (end - at) * (i + 1) as f64 / steps as f64;
                p.line(point(a), point(b), stroke, color);
            }
            at = end;
        }
    });
}

fn quota_ink(used: f64) -> Color {
    Color::hex(if used >= 95. {
        0xd75050
    } else if used >= 80. {
        0xe39427
    } else {
        COLORS[0]
    })
}

fn card(ui: &mut Ui<'_>, draw: impl FnOnce(&mut Ui<'_>)) {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .p(15)
        .gap(10)
        .rounded(13)
        .bg(t.surface)
        .border(1, t.border)
        .children(draw);
}
fn bars(ui: &mut Ui<'_>, series: &[u64], height: f32, ink: Color) {
    let track = ui.theme().foreground.alpha(0.08);
    let max = series.iter().copied().max().unwrap_or(0).max(1) as f32;
    // The parent row still has the full viewport while its two cards are being
    // built. Resolve the plot's width against the card at layout time.
    ui.canvas(cpui::Sizing::Percent(1.), height)
        .pointer_events_none()
        .paint(|p| {
            let (w, h) = p.size();
            for i in 1..=4 {
                let y = h * i as f32 / 4.;
                p.line((0., y), (w, y), 1., track);
            }
            let stride = w / series.len().max(1) as f32;
            for (index, n) in series.iter().enumerate() {
                if *n == 0 {
                    continue;
                }
                let x = index as f32 * stride;
                let height = (*n as f32 / max * h).max(2.);
                p.rounded(
                    Rect::new(x, h - height, (stride * 0.78).max(1.), height),
                    2f32.min(stride / 3.),
                    ink,
                );
            }
        });
}

fn heatmap(ui: &mut Ui<'_>, days: &[u64]) {
    let max = days.iter().copied().max().unwrap_or(0).max(1) as f32;
    let blank = ui.theme().foreground.alpha(0.075);
    ui.canvas(cpui::Sizing::Percent(1.), 98.)
        .pointer_events_none()
        .paint(|p| {
            let (w, h) = p.size();
            let (step, side) = (w / 53., h / 7.);
            for (i, &n) in days.iter().enumerate() {
                let c = if n == 0 {
                    blank
                } else {
                    Color::hex(0xe97e43).alpha(0.22 + 0.78 * (n as f32 / max).sqrt())
                };
                p.rounded(
                    Rect::new(
                        (i / 7) as f32 * step,
                        (i % 7) as f32 * side,
                        (step - 2.).max(1.),
                        side - 1.,
                    ),
                    1.5,
                    c,
                );
            }
        });
}
fn windows(ui: &mut Ui<'_>, agents: &[arco_proto::AgentInfo], remaining: bool, zh: bool) {
    let now = crate::wall_time::now_ms();
    let mut any = false;
    for agent in agents.iter().filter(|a| !a.rate_limits.is_empty()) {
        any = true;
        ui.key(&agent.id, |ui| {
            let mark = if agent.id == "magpie"
                && agent
                    .rate_limits
                    .iter()
                    .any(|l| l.label.starts_with("claude"))
            {
                "claude"
            } else {
                &agent.id
            };
            let icon = assets::icon_color_at(ui, mark, true, ui.theme().foreground, 16.);
            ui.row().w_fill().items_center().gap(7).children(|ui| {
                ui.image(&icon).size(16, 16);
                ui.text(&agent.name)
                    .font_semibold()
                    .text_size(13.)
                    .w_fill()
                    .truncate();
            });
            for limit in &agent.rate_limits {
                let used = limit.used_percent.clamp(0., 100.);
                let n = if remaining { 100. - used } else { used };
                let label = limit
                    .label
                    .strip_prefix("claude · ")
                    .unwrap_or(&limit.label);
                let label = if zh {
                    label.replace("5h", "5 小时").replace("7d", "7 天")
                } else {
                    label.to_owned()
                };
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ring(ui, 21., &[(n / 100., quota_ink(used))]);
                    ui.text(&label).text_size(12.).w_fill().truncate();
                    if let Some(reset) = limit.resets_at {
                        let reset = crate::settings::agents::limit_reset(Some(reset), now);
                        ui.text(reset).muted().text_size(11.).truncate();
                    }
                    ui.text(format!("{n:.0}%"))
                        .tabular_nums(true)
                        .font_medium()
                        .text_size(12.);
                });
            }
        });
    }
    if !any {
        ui.text(if zh {
            "暂无可读取的套餐额度"
        } else {
            "No reported plan limits"
        })
        .muted()
        .text_size(12.);
    }
}
fn window_head(ui: &mut Ui<'_>, remaining: &mut bool, zh: bool) {
    ui.row().w_fill().gap(6).items_center().children(|ui| {
        ui.text(if zh { "套餐限额" } else { "Plan limits" })
            .font_semibold()
            .w_fill();
        ui.segmented(remaining).small().children(|items| {
            items.item(false, if zh { "已用" } else { "Used" });
            items.item(true, if zh { "剩余" } else { "Left" });
        });
    });
}

impl Conversation {
    fn show_usage(&mut self) {
        self.product.usage_board.popup = false;
        self.product.usage_board.open = true;
        self.product.workflows.page = None;
        self.product.settings_page = None;
        self.panel_picker = false;
        #[cfg(windows)]
        {
            self.return_local();
            self.collapse_browser();
        }
        self.read_usage_board();
    }

    fn read_usage_board(&mut self) {
        let board = &mut self.product.usage_board;
        if board.busy || !self.product.connected {
            return;
        }
        board.ticket += 1;
        board.busy = true;
        board.due = None;
        board.error = None;
        let ticket = board.ticket;
        self.rpc(
            "usage.summary",
            json!({"bounds":bounds(crate::wall_time::now_ms()),"detail":true}),
            Pending::UsageBoard(ticket),
        );
    }

    pub(crate) fn usage_navigation(&mut self, ui: &mut Ui<'_>, hover: Color) {
        let zh = assets::current_language().starts_with("zh");
        let label = if zh { "用量" } else { "Usage" };
        let icon = assets::usage_icon(ui);
        let board = &self.product.usage_board;
        let mut clicked = false;
        ui.row().w_fill().px(8).h(34).items_center().children(|ui| {
            clicked = ui
                .action_row(label, Some(board.open), |ui, row| {
                    let fill = if board.open {
                        ui.theme().accent.alpha(0.10)
                    } else if row.hovered() {
                        hover
                    } else {
                        hover.alpha(0.)
                    };
                    ui.row()
                        .w_fill()
                        .h(32)
                        .items_center()
                        .px(crate::sidebar::grid::PAD)
                        .gap(crate::sidebar::grid::PAD)
                        .rounded(crate::sidebar::ROUND)
                        .bg(fill)
                        .children(|ui| {
                            ui.image(&icon).size(16, 16);
                            ui.text(label).text_size(13.5).w_fill().truncate();
                            if board.data.is_some() {
                                ui.text(short(board.summary.today, zh))
                                    .text_size(12.)
                                    .muted();
                            }
                        });
                })
                .clicked();
        });
        if clicked {
            if board.open {
                self.product.usage_board.open = false;
            } else {
                self.show_usage();
            }
        }
    }

    pub(crate) fn quota_button(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::current_language().starts_with("zh");
        let label = if zh { "套餐限额" } else { "Plan limits" };
        let top = self
            .product
            .agents
            .iter()
            .flat_map(|a| a.rate_limits.iter())
            .map(|l| l.used_percent)
            .max_by(f64::total_cmp);
        let mut trigger = None;
        ui.row().w(30).children(|ui| {
            trigger = Some(ui.action_row(label, None, |ui, _| {
                ui.row().size(30, 30).center().children(|ui| {
                    if let Some(used) = top {
                        ring(ui, 20., &[(used / 100., quota_ink(used))]);
                    } else {
                        let icon = assets::usage_icon(ui);
                        ui.image(&icon).size(16, 16);
                    }
                });
            }));
        });
        let Some(trigger) = trigger else { return };
        let mut open = self.product.usage_board.popup;
        if trigger.clicked() {
            open = !open;
            if open {
                self.fetch("agents.list", json!({}), "agents");
            }
        }
        if !open {
            self.product.usage_board.popup = false;
            return;
        }
        let mut jump = false;
        let height = (ui.window_size().1 - 194.).clamp(130., 450.);
        let width = (ui.window_size().0 - 28.).clamp(228., 386.);
        let board = &mut self.product.usage_board;
        ui.popover(&trigger)
            .open(&mut open)
            .dialog(label)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(width)
            .compact()
            .children(|ui| {
                ui.column().w_fill().p(14).gap(12).children(|ui| {
                    window_head(ui, &mut board.remaining, zh);
                    ui.separator();
                    ui.scroll().w_fill().max_h(height).gap(10).children(|ui| {
                        windows(ui, &self.product.agents, board.remaining, zh);
                    });
                    ui.separator();
                    let icon = assets::usage_icon(ui);
                    jump = ui
                        .button(if zh {
                            "在用量页打开"
                        } else {
                            "Open usage dashboard"
                        })
                        .icon(&icon)
                        .icon_size(15.)
                        .ghost()
                        .small()
                        .w_fill()
                        .clicked();
                });
            });
        board.popup = open;
        if jump {
            self.show_usage();
        }
    }

    pub(crate) fn usage_dashboard(&mut self, ui: &mut Ui<'_>, width: f32) {
        let zh = assets::current_language().starts_with("zh");
        let tr = |cn, en| if zh { cn } else { en };
        if self
            .product
            .usage_board
            .due
            .is_some_and(|at| Instant::now() >= at)
        {
            self.read_usage_board();
        }
        let mut refresh = false;
        let agents = &self.product.agents;
        let board = &mut self.product.usage_board;
        if let Some(at) = board.due {
            ui.request_repaint_after(
                at.saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(500)),
            );
        }
        let mut close = ui.take_key(cpui::Key::Escape);
        let wide = width >= 800.;
        ui.column().fill().gap(0).children(|ui| {
            ui.row()
                .w_fill()
                .h(48)
                .px(18)
                .gap(8)
                .items_center()
                .children(|ui| {
                    close |= assets::button(ui, "arrow-left", assets::t("common.close"));
                    let icon = assets::usage_icon(ui);
                    ui.image(&icon).size(17, 17);
                    ui.text(tr("用量", "Usage")).font_semibold();
                });
            let pad = if width > 620. { 24. } else { 12. };
            ui.scroll().fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(pad)
                    .pt(8)
                    .pb(36)
                    .gap(14)
                    .children(|ui| {
                        let row = if wide { ui.row() } else { ui.column() };
                        row.w_fill().gap(12).children(|ui| {
                            card(ui, |ui| {
                                ui.text(tr("今日用量", "Today"))
                                    .font_medium()
                                    .text_size(13.);
                                ui.row().w_fill().gap(10).items_center().children(|ui| {
                                    ui.text(short(board.summary.today, zh))
                                        .text_size(28.)
                                        .font_semibold();
                                    ui.text("tokens").muted().text_size(12.);
                                });
                                let s = &board.summary.days;
                                if s.len() >= 30 {
                                    bars(ui, &s[s.len() - 30..], 38., Color::hex(COLORS[0]));
                                    ui.text(format!(
                                        "{}  {} tokens",
                                        tr("近 30 天", "Last 30 days"),
                                        short(s[s.len() - 30..].iter().sum(), zh)
                                    ))
                                    .muted()
                                    .text_size(12.);
                                }
                            });
                            card(ui, |ui| {
                                window_head(ui, &mut board.remaining, zh);
                                ui.scroll()
                                    .w_fill()
                                    .max_h(138)
                                    .gap(7)
                                    .children(|ui| windows(ui, agents, board.remaining, zh));
                            });
                        });
                        let row = if wide {
                            ui.row().items_center()
                        } else {
                            ui.column()
                        };
                        let mut changed = false;
                        row.w_fill().gap(8).children(|ui| {
                            let labels = if zh {
                                ["今天", "7 天", "30 天", "90 天", "1 年", "全部"]
                            } else {
                                ["Today", "7d", "30d", "90d", "1y", "All"]
                            };
                            if width < 480. {
                                let choices: Vec<_> = labels.into_iter().enumerate().collect();
                                changed |= ui
                                    .select(&mut board.range, &choices)
                                    .small()
                                    .w_fill()
                                    .aria_label(tr("时间", "Period"))
                                    .changed();
                            } else {
                                changed |=
                                    ui.segmented(&mut board.range).small().children(|group| {
                                        for (i, name) in labels.iter().enumerate() {
                                            group.item(i, *name);
                                        }
                                    });
                            }
                            if wide {
                                ui.spacer();
                            }
                            ui.row().gap(6).items_center().children(|ui| {
                                let mut choices = vec![(
                                    String::new(),
                                    tr("全部智能体", "All agents").to_owned(),
                                )];
                                if let Some(data) = &board.data {
                                    for id in &data.agents {
                                        let name = agents
                                            .iter()
                                            .find(|a| a.id == *id)
                                            .map_or(id, |a| &a.name);
                                        choices.push((id.clone(), name.clone()));
                                    }
                                }
                                changed |= ui
                                    .select(&mut board.filter, &choices)
                                    .small()
                                    .w(156)
                                    .aria_label(assets::t("settings.agents"))
                                    .changed();
                                refresh = assets::button(ui, "refresh-cw", tr("刷新", "Refresh"));
                                if assets::button(ui, "copy", tr("复制统计", "Copy statistics"))
                                {
                                    let mut out = String::from("Group\tTokens\n");
                                    for (key, n) in &board.summary.groups {
                                        out.push_str(&format!(
                                            "{}\t{n}\n",
                                            key.replace(['\n', '\r', '\t'], " ")
                                        ));
                                    }
                                    ui.copy_text(out);
                                }
                            });
                        });
                        if changed {
                            board.rebuild();
                        }
                        if let Some(err) = &board.error {
                            ui.text(err).text_color(Color::hex(0xdc5a54)).w_fill();
                        }
                        if board.busy || board.data.as_ref().is_some_and(|v| v.reading.is_some()) {
                            ui.row().items_center().gap(8).children(|ui| {
                                crate::activity::loading(ui, 14.);
                                ui.text(tr("正在汇总本机记录…", "Reading local records…"))
                                    .text_size(12.)
                                    .muted();
                            });
                        }
                        board.metrics(ui, zh, wide);
                    });
            });
        });
        if close {
            board.open = false;
        }
        if refresh {
            self.fetch("agents.refresh", json!({}), "agents");
            self.read_usage_board();
        }
    }
}
impl Board {
    fn metrics(&mut self, ui: &mut Ui<'_>, zh: bool, wide: bool) {
        let tr = |cn, en| if zh { cn } else { en };
        let summary = &self.summary;
        let tokens = &summary.total;
        let n = total(tokens);
        let pct = if tokens.input == 0 {
            "—".into()
        } else {
            format!(
                "{:.1}%",
                tokens.cached_input as f64 * 100. / tokens.input as f64
            )
        };
        let cost = if summary.priced == 0 {
            "—".into()
        } else {
            format!("${:.2}", summary.cost)
        };
        let metrics = [
            (
                "Token",
                short(n, zh),
                format!(
                    "{} {}  ·  {} {}",
                    tr("输入", "In"),
                    short(tokens.input, zh),
                    tr("输出", "Out"),
                    short(tokens.output, zh)
                ),
            ),
            (
                tr("请求数", "Requests"),
                short(tokens.requests, zh),
                format!("{} {}", short(tokens.turns, zh), tr("轮对话", "turns")),
            ),
            (
                tr("参考费用", "Estimate"),
                cost,
                format!(
                    "{} {} tokens",
                    tr("已计价", "Priced"),
                    short(summary.priced, zh)
                ),
            ),
            (
                tr("缓存读取占比", "Cache share"),
                pct,
                format!(
                    "{} {} tokens",
                    tr("读取", "Read"),
                    short(tokens.cached_input, zh)
                ),
            ),
        ];
        for pair in metrics.chunks(if wide { 4 } else { 2 }) {
            ui.row().w_fill().gap(10).children(|ui| {
                for (name, value, note) in pair {
                    card(ui, |ui| {
                        ui.text(*name).font_medium().text_size(13.).truncate();
                        ui.text(value)
                            .font_semibold()
                            .text_size(22.)
                            .tabular_nums(true)
                            .truncate();
                        ui.text(note)
                            .text_size(11.)
                            .muted()
                            .w_fill()
                            .truncate()
                            .tooltip(note);
                    });
                }
            });
        }
        let row = if wide { ui.row() } else { ui.column() };
        row.w_fill().gap(12).children(|ui| {
            card(ui, |ui| {
                ui.text(if self.range == 0 {
                    tr("每小时用量", "Hourly tokens")
                } else {
                    tr("每日用量", "Daily tokens")
                })
                .font_semibold();
                let peak = self
                    .summary
                    .series
                    .iter()
                    .copied()
                    .max()
                    .unwrap_or_default();
                ui.text(format!("{}  {}", tr("峰值", "Peak"), short(peak, zh)))
                    .muted()
                    .text_size(12.);
                bars(ui, &self.summary.series, 156., Color::hex(0x7861c7));
                ui.row().w_fill().children(|ui| {
                    let today = self.range == 0;
                    ui.text(if today { "0h" } else { tr("起始", "Start") })
                        .muted()
                        .text_size(11.);
                    ui.spacer();
                    ui.text(if today { "23h" } else { tr("今天", "Today") })
                        .muted()
                        .text_size(11.);
                });
                if n == 0 && !self.busy {
                    ui.text(tr(
                        "当前范围没有用量记录",
                        "No usage recorded in this range",
                    ))
                    .text_size(12.)
                    .muted();
                }
            });
            card(ui, |ui| {
                let mut mode = self.group;
                let labels = if zh {
                    ["模型", "项目", "智能体", "类型"]
                } else {
                    ["Model", "Project", "Agent", "Type"]
                };
                if ui.segmented(&mut mode).small().w_fill().children(|group| {
                    for (i, label) in labels.iter().enumerate() {
                        group.item(i, *label);
                    }
                }) {
                    self.group = mode;
                    self.rebuild();
                }
                let slices: Vec<_> = self
                    .summary
                    .groups
                    .iter()
                    .enumerate()
                    .take(6)
                    .map(|(i, (_, v))| (*v as f64 / n.max(1) as f64, Color::hex(COLORS[i])))
                    .collect();
                ui.row().w_fill().items_center().gap(16).children(|ui| {
                    ring(ui, 64., &slices);
                    ui.column().w_fill().gap(3).children(|ui| {
                        ui.text(format!("{} tokens", short(n, zh)))
                            .font_semibold()
                            .text_size(18.)
                            .truncate();
                        ui.text(format!(
                            "{} {}",
                            self.summary.groups.len(),
                            labels[self.group]
                        ))
                        .muted()
                        .text_size(12.);
                    });
                });
                ui.scroll().w_fill().max_h(135.).gap(6).children(|ui| {
                    for (i, (name, value)) in self.summary.groups.iter().enumerate() {
                        let color = COLORS
                            .get(i)
                            .copied()
                            .map(Color::hex)
                            .unwrap_or(ui.theme().muted_foreground);
                        let label = if self.group == 1 {
                            name.rsplit(['/', '\\']).next().unwrap_or(name)
                        } else {
                            name.as_str()
                        };
                        ui.row().w_fill().items_center().gap(7).children(|ui| {
                            ui.row().size(8, 8).rounded(3).bg(color).children(|_| {});
                            ui.text(label)
                                .text_size(12.)
                                .w_fill()
                                .truncate()
                                .tooltip(name);
                            ui.text(short(*value, zh)).text_size(12.).tabular_nums(true);
                            ui.text(format!("{:.1}%", *value as f64 * 100. / n.max(1) as f64))
                                .muted()
                                .text_size(11.)
                                .tabular_nums(true);
                        });
                    }
                });
            });
        });
        if !self.summary.days.is_empty() {
            let days = &self.summary.days;
            let active = days.iter().filter(|n| **n > 0).count();
            let streak = days.iter().rev().take_while(|n| **n > 0).count();
            card(ui, |ui| {
                ui.row().gap(8).items_center().w_fill().children(|ui| {
                    ui.text(tr("活动 · 最近 12 个月", "Activity · Last 12 months"))
                        .font_semibold()
                        .w_fill()
                        .truncate();
                    ui.text(format!("{} {active} / 365", tr("活跃天数", "Active days")))
                        .muted()
                        .text_size(12.);
                });
                heatmap(ui, days);
                ui.text(format!(
                    "{} {streak}   ·   {} {} tokens",
                    tr("连续活跃天数", "Current streak"),
                    tr("活跃日均", "Daily average"),
                    short(days.iter().sum::<u64>() / active.max(1) as u64, zh)
                ))
                .muted()
                .text_size(12.)
                .w_fill();
            });
        }
        ui.text(tr("按本机记录统计。费用按已知 Claude 模型参考单价估算，未定价的模型不计入；缓存写入按输入估算。","Based on local records. Estimates cover priced Claude models only and count cache writes at the input rate.")).text_size(12.).muted().w_fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{RateLimit, rpc::UsageRow};
    fn fixture() -> Board {
        let mut b = Board::default();
        let rows = (1..389)
            .map(|i| UsageRow {
                period: i,
                agent_id: "magpie".into(),
                model: Some(
                    if i % 3 == 0 {
                        "claude/claude-opus-5-6"
                    } else {
                        "claude/claude-sonnet-5-6"
                    }
                    .into(),
                ),
                cwd: Some("D:/workspace".into()),
                tokens: UsageTokens {
                    requests: 4,
                    turns: 2,
                    input: ((i as u64 * 17) % 41) * 10762,
                    output: 9152,
                    cached_input: 4500,
                    reasoning: 0,
                },
            })
            .collect();
        b.received(
            0,
            Ok(UsageSummary {
                rows,
                agents: vec!["magpie".into()],
                reading: None,
            }),
        );
        b
    }
    #[test]
    fn calendar_and_totals_preserve_cache_and_unknown_prices() {
        let bins = bounds(crate::wall_time::now_ms());
        assert!(bins.windows(2).all(|p| p[0] < p[1]) && bins.len() <= 401);
        let mut b = fixture();
        assert_eq!(b.summary.total.requests, 96);
        assert_eq!(b.summary.today, total(&b.summary.total));
        assert_eq!(
            b.summary.groups.iter().map(|(_, n)| *n).sum::<u64>(),
            b.summary.today
        );
        assert!(rates("unknown").is_none());
        b.range = 1;
        b.rebuild();
        assert_eq!(b.summary.series.len(), 7);
        assert_eq!(b.summary.total.requests, 120);
        b.filter = "other".into();
        b.rebuild();
        assert_eq!(b.summary.total.requests, 0);
    }
    #[cfg(windows)]
    #[test]
    fn quota_and_dashboard_preview() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, false);
                if self.0.product.usage_board.open {
                    self.0.usage_dashboard(ui, ui.window_size().0);
                } else {
                    ui.column().fill().p(18).children(|ui| {
                        ui.spacer();
                        self.0.quota_button(ui);
                    });
                }
            }
        }
        let mut app = crate::render_tests::conversation_fixture();
        app.product.prefs = json!({"language":"zh"});
        app.product.usage_board = fixture();
        let mut agent:arco_proto::AgentInfo=serde_json::from_value(json!({
            "id":"magpie","name":"Magpie","kind":"acp","installed":true,
            "auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":false,"resume":true,"listSessions":true}
        })).unwrap();
        agent.rate_limits = vec![
            RateLimit {
                label: "claude · 5h".into(),
                used_percent: 28.,
                resets_at: None,
                detail: None,
            },
            RateLimit {
                label: "claude · 7d".into(),
                used_percent: 12.,
                resets_at: None,
                detail: None,
            },
        ];
        app.product.agents = vec![agent];
        let mut d = crate::test_driver::Driver::with_size(Page(app), 1140., 920.);
        for _ in 0..3 {
            d.frame();
        }
        d.click(cpui::accesskit::Role::Button, "套餐限额");
        for _ in 0..4 {
            d.frame();
        }
        crate::render_tests::save(&d.r, "plan-popup");
        d.click(cpui::accesskit::Role::Button, "在用量页打开");
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.0.product.usage_board.open);
        crate::render_tests::save(&d.r, "usage-board");
        let quota = d
            .node(cpui::accesskit::Role::RadioButton, "剩余")
            .bounds()
            .unwrap();
        assert!(quota.x1 < 1140. && quota.x0 > 540., "{quota:?}");
    }
}
