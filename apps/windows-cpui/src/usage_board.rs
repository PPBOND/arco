//! Usage is read on demand. Keep the aggregations off the frame path until a filter changes.
use crate::{Conversation, application::Pending, assets};
use arco_proto::rpc::{UsageSummary, UsageTokens};
use cpui::{Color, LineCap, Path, Rect, StrokeStyle, Ui};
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
    first_account: Option<String>,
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
    series: Vec<TokenMix>,
    peak: u64,
    groups: Vec<(String, u64)>,
    priced: u64,
    cost: f64,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct TokenMix {
    uncached: u64,
    cached: u64,
    output: u64,
}

impl TokenMix {
    fn of(tokens: &UsageTokens) -> Self {
        let cached = tokens.cached_input.min(tokens.input);
        Self {
            uncached: tokens.input - cached,
            cached,
            output: tokens.output,
        }
    }

    fn add(&mut self, more: Self) {
        self.uncached += more.uncached;
        self.cached += more.cached;
        self.output += more.output;
    }

    fn bands(self) -> [u64; 3] {
        [self.uncached, self.cached, self.output]
    }

    fn total(self) -> u64 {
        self.uncached
            .saturating_add(self.cached)
            .saturating_add(self.output)
    }
}

fn total(t: &UsageTokens) -> u64 {
    t.input.saturating_add(t.output)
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
            series: vec![TokenMix::default(); if days == 1 { 24 } else { days }],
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
                result.series.resize(bucket + 1, TokenMix::default());
            }
            let mix = TokenMix::of(t);
            result.series[bucket].add(mix);
            let sum = &mut result.total;
            sum.input += t.input;
            sum.cached_input += mix.cached;
            sum.output += t.output;
            sum.requests += t.requests;
            sum.turns += t.turns;
            sum.reasoning += t.reasoning;
            let model = row.model.as_deref().unwrap_or("—");
            if let Some(estimate) = row.estimate {
                result.priced += estimate.tokens.min(n);
                result.cost += estimate.usd_nanos as f64 / 1e9;
            }
            if self.group != 3 {
                let key = match self.group {
                    1 => row.cwd.as_deref().unwrap_or("—"),
                    2 => &row.agent_id,
                    _ => model,
                };
                *groups.entry(key.to_owned()).or_default() += n;
            }
        }
        if self.group == 3 {
            groups.extend(
                ["Input", "Cache", "Output"]
                    .into_iter()
                    .zip(TokenMix::of(&result.total).bands())
                    .map(|(name, count)| (name.to_owned(), count)),
            );
        }
        result.peak = result
            .series
            .iter()
            .copied()
            .map(TokenMix::total)
            .max()
            .unwrap_or(0);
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

fn quota_ink(ui: &Ui<'_>, used: f64) -> Color {
    if used >= 95. {
        crate::work_header::token("errorForeground")
    } else if used >= 80. {
        crate::work_header::token("warningForeground")
    } else {
        ui.theme().accent
    }
}

/// How much of a limit is used now. Past its reset the window has started again, whatever the
/// last reading says.
fn used_now(limit: &arco_proto::RateLimit, now: i64) -> f64 {
    if limit.resets_at.is_some_and(|at| at <= now) {
        0.
    } else {
        limit.used_percent.clamp(0., 100.)
    }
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

fn token_colors(theme: &cpui::Theme) -> [Color; 3] {
    [theme.accent, Color::hex(COLORS[2]), Color::hex(COLORS[1])]
}

fn token_label(name: &str, zh: bool) -> &str {
    match (name, zh) {
        ("Input", true) => "非缓存输入",
        ("Cache", true) => "缓存读取",
        ("Output", true) => "输出",
        ("Input", false) => "Uncached input",
        ("Cache", false) => "Cache reads",
        _ => name,
    }
}

fn swatch(ui: &mut Ui<'_>, ink: Color) {
    ui.row().size(8, 8).rounded(3).bg(ink).children(|_| {});
}

fn share_bar(ui: &mut Ui<'_>, share: f64, ink: Color) {
    let track = ui.theme().foreground.alpha(0.08);
    ui.row().w_fill().h(4).rounded(2).bg(track).children(|ui| {
        if share > 0. {
            ui.row()
                .w(cpui::Sizing::Percent(share.min(1.) as f32))
                .h(4)
                .rounded(2)
                .bg(ink)
                .children(|_| {});
        }
    });
}

fn bars(ui: &mut Ui<'_>, series: &[TokenMix], peak: u64, height: f32) {
    let track = ui.theme().foreground.alpha(0.08);
    let colors = token_colors(&ui.theme());
    let max = peak.max(1) as f32;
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
            let width = (stride * 0.76).max(1.);
            for (index, mix) in series.iter().enumerate() {
                let x = index as f32 * stride;
                let mut at = h;
                for (n, ink) in mix.bands().into_iter().zip(colors) {
                    if n > 0 {
                        let segment = n as f32 / max * h;
                        at -= segment;
                        p.rounded(Rect::new(x, at, width, segment), 0., ink);
                    }
                }
            }
        });
}

fn today_card(ui: &mut Ui<'_>, summary: &Summary, zh: bool) {
    let theme = ui.theme();
    let ink = theme.accent;
    ui.row()
        .w_fill()
        .p(16)
        .gap(14)
        .items_center()
        .rounded(13)
        .bg(theme.surface.mix(ink, 0.085))
        .border(1, ink.alpha(0.20))
        .children(|ui| {
            ui.column().w_fill().gap(5).children(|ui| {
                ui.text(if zh { "今日用量" } else { "Today" })
                    .font_medium()
                    .text_size(13.);
                ui.row().w_fill().items_center().gap(7).children(|ui| {
                    ui.text(short(summary.today, zh))
                        .text_size(28.)
                        .font_semibold()
                        .tabular_nums(true);
                    ui.text("tokens").muted().text_size(12.);
                });
                let recent = &summary.days[summary.days.len().saturating_sub(30)..];
                ui.text(format!(
                    "{}  {} tokens",
                    if zh { "近 30 天" } else { "Last 30 days" },
                    short(recent.iter().sum(), zh)
                ))
                .muted()
                .text_size(11.5)
                .truncate()
                .w_fill();
            });
            if summary.days.len() >= 30 {
                let recent = &summary.days[summary.days.len() - 30..];
                let peak = recent.iter().copied().max().unwrap_or(0).max(1) as f32;
                ui.canvas(cpui::Sizing::Percent(0.43), 64.)
                    .pointer_events_none()
                    .paint(|p| {
                        let (w, h) = p.size();
                        let step = (w - 8.).max(0.) / (recent.len() - 1) as f32;
                        let mut path = Path::new();
                        let y = |n: u64| h - 4. - n as f32 / peak * (h - 8.);
                        path.move_to(4., y(recent[0]));
                        for (i, &n) in recent.iter().enumerate().skip(1) {
                            path.line_to(4. + i as f32 * step, y(n));
                        }
                        p.stroke_path(&path, StrokeStyle::new(2.).cap(LineCap::Round), ink);
                        let end = (
                            4. + (recent.len() - 1) as f32 * step,
                            y(recent[recent.len() - 1]),
                        );
                        path.line_to(end.0, h).line_to(4., h).close();
                        p.fill_path(&path, cpui::FillRule::NonZero, ink.alpha(0.16));
                        p.rounded(Rect::new(end.0 - 2.5, end.1 - 2.5, 5., 5.), 2.5, ink);
                    });
            }
        });
}

fn heatmap(ui: &mut Ui<'_>, days: &[u64]) {
    let max = days.iter().copied().max().unwrap_or(0).max(1) as f32;
    let blank = ui.theme().foreground.alpha(0.075);
    let ink = ui.theme().accent;
    ui.canvas(cpui::Sizing::Percent(1.), 98.)
        .pointer_events_none()
        .paint(|p| {
            let (w, h) = p.size();
            let (step, side) = (w / 53., h / 7.);
            for (i, &n) in days.iter().enumerate() {
                let c = if n == 0 {
                    blank
                } else {
                    ink.alpha(0.2 + 0.8 * (n as f32 / max).sqrt())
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
/// One limit of an account, taken apart so that its line says only what the card does not.
struct Window<'a> {
    limit: &'a arco_proto::RateLimit,
    /// The models it counts, where the agent has limits for several groups of them.
    scope: &'a str,
    /// How long it runs, such as `7d`, or `7d · Fable` when it counts a single model.
    span: &'a str,
    used: f64,
}

/// The length of a span in minutes, or 0 when it does not say.
fn minutes(span: &str) -> u32 {
    let head = span.split(" · ").next().unwrap_or_default();
    [("m", 1), ("h", 60), ("d", 1440)]
        .into_iter()
        .find_map(|(unit, scale)| {
            let count = head.strip_suffix(unit)?.parse::<u32>().ok()?;
            Some(count.saturating_mul(scale))
        })
        .unwrap_or(0)
}

fn span_name(span: &str, zh: bool) -> String {
    if !zh || minutes(span) == 0 {
        return span.to_owned();
    }
    let (head, model) = span.split_at(span.find(" · ").unwrap_or(span.len()));
    let (count, unit) = head.split_at(head.len() - 1);
    let unit = match unit {
        "d" => "天",
        "h" => "小时",
        _ => "分钟",
    };
    [count, " ", unit, model].concat()
}

/// Show shared limits first, then each model group, longest window first within each group.
fn limit_windows(agent: &arco_proto::AgentInfo, now: i64) -> Vec<Window<'_>> {
    let harness = arco_proto::harness_of(&agent.id);
    let mut windows: Vec<_> = agent
        .rate_limits
        .iter()
        .map(|limit| {
            let label = limit
                .label
                .strip_prefix("claude · ")
                .unwrap_or(&limit.label);
            let (scope, span) = label
                .strip_suffix(')')
                .and_then(|label| label.rsplit_once(" ("))
                .filter(|(_, span)| minutes(span) > 0)
                .unwrap_or(("", label));
            // `codex (7d)` on the card of Codex would only repeat its name.
            let scope = if scope.eq_ignore_ascii_case(harness) {
                ""
            } else {
                scope
            };
            Window {
                limit,
                scope,
                span,
                used: used_now(limit, now),
            }
        })
        .collect();
    let mut scopes = vec![""];
    for window in &windows {
        if !scopes.contains(&window.scope) {
            scopes.push(window.scope);
        }
    }
    windows.sort_by_key(|window| {
        (
            scopes.iter().position(|scope| *scope == window.scope),
            std::cmp::Reverse(minutes(window.span)),
            window.span.contains(" · "),
        )
    });
    windows
}

/// The outside ring belongs to the first line. In the popup the mark lives in the heading.
fn rings(ui: &mut Ui<'_>, mark: Option<&str>, windows: &[Window<'_>], remaining: bool) {
    let side = if mark.is_some() { 52. } else { 36. };
    let (stroke, gap, size) = match windows.len() {
        0..=2 => (4., 2., 18.),
        3 => (3.5, 1.5, 14.),
        4 => (3., 1.2, 14.),
        n => (10. / n as f32, 5. / n as f32, 14.),
    };
    let theme = ui.theme();
    let track = theme
        .foreground
        .alpha(if theme.is_dark() { 0.17 } else { 0.10 });
    let colors: Vec<_> = windows.iter().map(|w| quota_ink(ui, w.used)).collect();
    ui.stack().size(side, side).center().children(|ui| {
        ui.canvas(side, side).pointer_events_none().paint(|p| {
            use std::f32::consts::{FRAC_PI_2, TAU};
            let center = (side / 2., side / 2.);
            let mut path = Path::new();
            for (i, (window, &ink)) in windows.iter().zip(&colors).enumerate() {
                let radius = (side - stroke) / 2. - i as f32 * (stroke + gap);
                p.circle(center, radius, stroke, track);
                let share = (shown(window.used, remaining) / 100.).clamp(0., 1.) as f32;
                if share >= 1. {
                    p.circle(center, radius, stroke, ink);
                } else if share > 0. {
                    path.clear();
                    // Leave room for both round caps so a nearly full ring still has a gap.
                    let cap = (stroke / (2. * radius)).min(share * TAU * 0.49);
                    path.arc(
                        center,
                        radius,
                        cap - FRAC_PI_2,
                        share * TAU - FRAC_PI_2 - cap,
                    );
                    let style = StrokeStyle::new(stroke).cap(LineCap::Round);
                    p.stroke_path(&path, style, ink);
                }
            }
        });
        if let Some(mark) = mark {
            let icon = assets::icon_color_at(ui, mark, true, theme.foreground, size);
            ui.image(&icon).size(size, size);
        }
    });
}

fn shown(used: f64, remaining: bool) -> f64 {
    if remaining { 100. - used } else { used }
}

/// How long ago limits were read, in the words of the settings.
fn read_age(at: i64, now: i64) -> String {
    let age = now.saturating_sub(at);
    if age < 60_000 {
        assets::t("usage.updatedNow").into()
    } else {
        let span = crate::settings::agents::limit_span(age);
        assets::t("usage.updated").replace("{time}", &span)
    }
}

/// How long a window runs, when it starts again, and how much of it is used or left.
fn window_line(ui: &mut Ui<'_>, window: &Window<'_>, remaining: bool, now: i64, zh: bool) {
    let n = shown(window.used, remaining);
    let ink = quota_ink(ui, window.used);
    let scale = ui.theme().text_scale;
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        let name = ui
            .text(if window.scope.is_empty() {
                span_name(window.span, zh)
            } else {
                short_window(window, zh)
            })
            .text_size(12.)
            .w_fill()
            .truncate();
        match &window.limit.detail {
            Some(detail) => name.tooltip(detail),
            None if !window.scope.is_empty() => name.tooltip(&window.limit.label),
            None => name,
        };
        if window.limit.resets_at.is_some() {
            let reset = crate::settings::agents::limit_reset(window.limit.resets_at, now);
            ui.text(reset).muted().text_size(11.).truncate();
        }
        ui.text(format!("{n:.0}%"))
            .tabular_nums(true)
            .font_bold()
            .text_size(12.5)
            .text_align(cpui::Align::End)
            .w(44. * scale)
            .when(window.used >= 80., |text| text.text_color(ink));
    });
}

fn account_mark(agent: &arco_proto::AgentInfo) -> &str {
    if agent.id == "magpie"
        && agent
            .rate_limits
            .iter()
            .any(|l| l.label.starts_with("claude"))
    {
        "claude"
    } else {
        &agent.id
    }
}

fn short_window(window: &Window<'_>, zh: bool) -> String {
    if window.scope.is_empty() {
        return window
            .span
            .split_once(" · ")
            .map_or_else(|| span_name(window.span, zh), |(_, name)| name.to_owned());
    }
    let scope = window
        .scope
        .rsplit_once(' ')
        .filter(|(_, tail)| {
            tail.eq_ignore_ascii_case("models") || tail.eq_ignore_ascii_case("model")
        })
        .map_or(window.scope, |(name, _)| name);
    format!("{} · {scope}", span_name(window.span, zh))
}

fn plan_label(agent: &arco_proto::AgentInfo) -> Option<&str> {
    agent
        .auth
        .account
        .as_deref()
        .map(str::trim)
        .filter(|label| agent.auth.state != arco_proto::AuthState::Required && !label.is_empty())
}

fn plan_badge(ui: &mut Ui<'_>, plan: &str) {
    let theme = ui.theme();
    ui.row()
        .max_w(136. * theme.text_scale)
        .px(5)
        .rounded(5)
        .bg(theme.foreground.alpha(0.06))
        .children(|ui| {
            ui.text(plan)
                .text_size(10.5)
                .line_height(14)
                .font_medium()
                .truncate()
                .tooltip(plan);
        });
}

enum QuotaAction {
    Open(String),
    Rename { id: String, name: String },
}

fn limit_tile(
    ui: &mut Ui<'_>,
    agent: &arco_proto::AgentInfo,
    windows: &[Window<'_>],
    remaining: bool,
    now: i64,
    zh: bool,
    can_rename: bool,
) -> Option<QuotaAction> {
    let theme = ui.theme();
    let plan = plan_label(agent);
    // Keep each window readable to assistive technology outside the heading button.
    let (heading, row) = ui
        .column()
        .w_fill()
        .p(8)
        .gap(6)
        .rounded(9)
        .bg(theme.surface)
        .hover(|style| style.bg(theme.accent.alpha(0.08)))
        .border(1, theme.foreground.alpha(0.07))
        .children_with_response(|ui| {
            let heading = ui.row().w_fill().items_center().gap(5).children(|ui| {
                let heading = ui.action_row(&agent.name, None, |ui, _| {
                    ui.row().w_fill().items_center().gap(5).children(|ui| {
                        let icon = assets::icon_color_at(
                            ui,
                            account_mark(agent),
                            true,
                            theme.foreground,
                            14.,
                        );
                        ui.image(&icon).size(14, 14);
                        ui.text(&agent.name)
                            .text_size(12.)
                            .font_medium()
                            .truncate()
                            .w_fill();
                    });
                });
                if let Some(plan) = plan {
                    plan_badge(ui, plan);
                }
                heading
            });
            ui.row().w_fill().items_center().gap(9).children(|ui| {
                rings(ui, None, windows, remaining);
                ui.column().w_fill().gap(1).children(|ui| {
                    for window in windows {
                        let label = short_window(window, zh);
                        ui.row().w_fill().items_center().gap(4).children(|ui| {
                            let ink = quota_ink(ui, window.used);
                            ui.text(label)
                                .muted()
                                .text_size(11.)
                                .line_height(14)
                                .w_fill()
                                .truncate();
                            ui.text(format!("{:.0}%", shown(window.used, remaining)))
                                .text_size(11.5)
                                .line_height(14)
                                .font_medium()
                                .tabular_nums(true)
                                .when(window.used >= 80., |t| t.text_color(ink));
                        });
                    }
                });
            });
            heading
        });
    if row.hovered() {
        ui.set_cursor(cpui::CursorIcon::Pointer);
    }
    if row.hovered() || heading.hovered() || heading.focused() {
        let mut lines = vec![agent.name.clone()];
        if let Some(plan) = plan {
            lines.push(plan.to_owned());
        }
        for window in windows {
            let reset = crate::settings::agents::limit_reset(window.limit.resets_at, now);
            lines.push(
                format!(
                    "{} {}  {:.0}%  {reset}",
                    window.scope,
                    span_name(window.span, zh),
                    shown(window.used, remaining)
                )
                .trim()
                .to_owned(),
            );
            if let Some(detail) = &window.limit.detail {
                lines.push(detail.clone());
            }
        }
        if let Some(at) = agent.rate_limits_updated_at {
            lines.push(read_age(at, now));
        }
        ui.tooltip(
            if row.hovered() { &row } else { &heading },
            lines.join("\n"),
        );
    }
    if can_rename
        && ui
            .pointer_menu(
                ("quota-account", &agent.id),
                heading.secondary_clicked() || row.secondary_clicked(),
            )
            .children(|ui| {
                assets::context_action(ui, "pencil", assets::t("thread.rename"), true, false)
            })
            == Some(true)
    {
        return Some(QuotaAction::Rename {
            id: agent.id.clone(),
            name: agent.name.clone(),
        });
    }
    (row.clicked() || heading.clicked()).then(|| QuotaAction::Open(agent.id.clone()))
}

fn limit_tiles(
    ui: &mut Ui<'_>,
    agents: &[arco_proto::AgentInfo],
    remaining: bool,
    zh: bool,
    width: f32,
    can_rename: bool,
) -> Option<QuotaAction> {
    let now = crate::wall_time::now_ms();
    let mut cards = agents
        .iter()
        .filter(|a| !a.rate_limits.is_empty())
        .map(|a| (a, limit_windows(a, now)))
        .peekable();
    if cards.peek().is_none() {
        no_limits(ui, zh);
    }
    let mut action = None;
    let short = |windows: &[Window<'_>]| windows.iter().all(|w| w.scope.is_empty());
    while let Some((agent, windows)) = cards.next() {
        let pair = width >= 310. * ui.theme().text_scale
            && short(&windows)
            && cards.peek().is_some_and(|(_, next)| short(next));
        ui.row().w_fill().gap(4).items_stretch().children(|ui| {
            let mut tile =
                |ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, windows: &[Window<'_>]| {
                    ui.key(&agent.id, |ui| {
                        if let Some(chosen) =
                            limit_tile(ui, agent, windows, remaining, now, zh, can_rename)
                        {
                            action = Some(chosen);
                        }
                    });
                };
            tile(ui, agent, &windows);
            if pair && let Some((agent, next)) = cards.next() {
                tile(ui, agent, &next);
            }
        });
    }
    action
}

fn no_limits(ui: &mut Ui<'_>, zh: bool) {
    ui.text(if zh {
        "暂无可读取的套餐额度"
    } else {
        "No reported plan limits"
    })
    .muted()
    .text_size(12.);
}

// Quota resets do not say when a subscription ends. Keep a user-entered calendar date
// with this device's preferences, separate for each profile and reported sign-in.
const SUBSCRIPTIONS: &str = "subscriptionDates";

fn subscription_key(agent: &arco_proto::AgentInfo) -> String {
    json!([
        agent.id,
        agent
            .auth
            .email
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_lowercase)
    ])
    .to_string()
}

fn saved_date(value: &serde_json::Value) -> Option<cpui::Date> {
    let [year, month, day] = value.as_array()?.as_slice() else {
        return None;
    };
    cpui::Date::new(
        year.as_i64()?.try_into().ok()?,
        month.as_u64()?.try_into().ok()?,
        day.as_u64()?.try_into().ok()?,
    )
}

fn subscription(
    ui: &mut Ui<'_>,
    date: &mut Option<cpui::Date>,
    agent: &arco_proto::AgentInfo,
    zh: bool,
) {
    let label = if zh {
        "订阅到期"
    } else {
        "Subscription ends"
    };
    let hint = match (zh, agent.auth.email.is_some()) {
        (true, true) => "手动记录，仅保存在此设备上",
        (true, false) => "未提供账号邮箱，日期按此智能体配置保存在本设备上",
        (false, true) => "Recorded manually on this device",
        (false, false) => {
            "No account email reported. This date belongs to this agent profile on this device."
        }
    };
    ui.text(label).text_size(11.5).muted().tooltip(hint);
    let mut theme = ui.theme();
    theme.control_height = theme.control_height_sm;
    theme.font_size = theme.font_size_sm;
    ui.with_theme(theme, |ui| {
        ui.date_picker(date)
            .placeholder(if zh { "手动设置" } else { "Set date" })
            .aria_label(format!("{} · {label}", agent.name))
            .tooltip(hint);
    });
    if date.is_some()
        && assets::button(
            ui,
            "x",
            if zh {
                "清除到期日"
            } else {
                "Clear end date"
            },
        )
    {
        *date = None;
    }
}

fn account(
    ui: &mut Ui<'_>,
    agent: &arco_proto::AgentInfo,
    remaining: bool,
    now: i64,
    zh: bool,
    date: &mut Option<cpui::Date>,
) {
    let theme = ui.theme();
    let windows = limit_windows(agent, now);
    let plan = plan_label(agent);
    ui.row()
        .w_fill()
        .items_center()
        .gap(14)
        .px(12)
        .py(10)
        .rounded(theme.radius)
        .bg(theme.foreground.alpha(0.04))
        .children(|ui| {
            rings(ui, Some(account_mark(agent)), &windows, remaining);
            ui.column().w_fill().gap(3).children(|ui| {
                let inline = ui.available_width()
                    >= (if plan.is_some() { 470. } else { 360. }) * theme.text_scale;
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(&agent.name)
                        .font_semibold()
                        .text_size(13.)
                        .w_fill()
                        .truncate()
                        .tooltip(&agent.name);
                    if let Some(plan) = plan {
                        plan_badge(ui, plan);
                    }
                    // The foot has the newest reading. An account that lags behind says so.
                    if let Some(at) = agent.rate_limits_updated_at
                        && now.saturating_sub(at) > HOUR
                    {
                        ui.text(read_age(at, now)).muted().text_size(11.).truncate();
                    }
                    if inline {
                        subscription(ui, date, agent, zh);
                    }
                });
                for window in &windows {
                    window_line(ui, window, remaining, now, zh);
                }
                if !inline {
                    ui.row()
                        .w_fill()
                        .items_center()
                        .gap(5)
                        .flex_wrap()
                        .children(|ui| subscription(ui, date, agent, zh));
                }
            });
        });
}

fn windows(
    ui: &mut Ui<'_>,
    agents: &[arco_proto::AgentInfo],
    remaining: bool,
    zh: bool,
    dates: &serde_json::Value,
    first: Option<&str>,
) -> Option<serde_json::Value> {
    let now = crate::wall_time::now_ms();
    let mut any = false;
    let mut changed = None;
    let accounts = agents.iter().filter(|a| !a.rate_limits.is_empty());
    let chosen = |a: &&arco_proto::AgentInfo| Some(a.id.as_str()) == first;
    for agent in accounts
        .clone()
        .filter(chosen)
        .chain(accounts.filter(|a| !chosen(a)))
    {
        any = true;
        let key = subscription_key(agent);
        let saved = saved_date(&dates[&key]);
        let mut date = saved;
        ui.key(&key, |ui| account(ui, agent, remaining, now, zh, &mut date));
        if date != saved {
            let mut entries = dates.as_object().cloned().unwrap_or_default();
            if let Some(day) = date {
                entries.insert(key, json!([day.year(), day.month(), day.day()]));
            } else {
                entries.remove(&key);
            }
            changed = Some(serde_json::Value::Object(entries));
        }
    }
    if !any {
        no_limits(ui, zh);
    }
    changed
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
    fn show_usage(&mut self, first_account: Option<String>) {
        self.product.usage_board.first_account = first_account;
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
                self.show_usage(None);
            }
        }
    }

    pub(crate) fn quota_button(&mut self, ui: &mut Ui<'_>) {
        let zh = assets::current_language().starts_with("zh");
        let label = if zh { "套餐限额" } else { "Plan limits" };
        let now = crate::wall_time::now_ms();
        let top = self
            .display_limits()
            .iter()
            .map(|l| used_now(l, now))
            .max_by(f64::total_cmp);
        let mut trigger = None;
        ui.row().w(30).children(|ui| {
            trigger = Some(ui.action_row(label, None, |ui, _| {
                ui.row().size(30, 30).center().children(|ui| {
                    if let Some(used) = top {
                        let ink = quota_ink(ui, used);
                        ring(ui, 20., &[(used / 100., ink)]);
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
        let mut selected = None;
        let height = (ui.window_size().1 - 150.).clamp(112., 320.);
        let width = (ui.window_size().0 - 28.).clamp(228., 356.);
        let can_rename = self.product.connected && !self.settings_read_only();
        let board = &mut self.product.usage_board;
        ui.popover(&trigger)
            .open(&mut open)
            .dialog(label)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(width)
            .compact()
            .children(|ui| {
                ui.column().w_fill().p(6).gap(5).children(|ui| {
                    ui.row().w_fill().pl(4).children(|ui| {
                        window_head(ui, &mut board.remaining, zh);
                    });
                    let well = ui.theme().foreground.alpha(0.045);
                    ui.scroll()
                        .w_fill()
                        .max_h(height)
                        .gap(4)
                        .p(4)
                        .rounded(10)
                        .bg(well)
                        .children(|ui| {
                            selected = limit_tiles(
                                ui,
                                &self.product.agents,
                                board.remaining,
                                zh,
                                width,
                                can_rename,
                            );
                        });
                    ui.row().w_fill().pl(4).gap(8).children(|ui| {
                        let read = self
                            .product
                            .agents
                            .iter()
                            .filter(|a| !a.rate_limits.is_empty())
                            .filter_map(|a| a.rate_limits_updated_at)
                            .max();
                        if let Some(at) = read {
                            ui.text(read_age(at, now))
                                .muted()
                                .text_size(11.)
                                .w_fill()
                                .truncate();
                        } else {
                            ui.spacer();
                        }
                        let icon = assets::usage_icon(ui);
                        jump = ui
                            .button(if zh {
                                "在用量页打开"
                            } else {
                                "Open usage dashboard"
                            })
                            .icon(&icon)
                            .icon_size(14.)
                            .ghost()
                            .small()
                            .clicked();
                    });
                });
            });
        board.popup = open;
        match selected {
            Some(QuotaAction::Open(id)) => self.show_usage(Some(id)),
            Some(QuotaAction::Rename { id, name }) => {
                board.popup = false;
                self.begin_rename(ui, "agent", &id, &name);
            }
            None if jump => self.show_usage(None),
            None => {}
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
        let mut dates = None;
        let saved = &self.product.prefs[SUBSCRIPTIONS];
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
                        let row = if wide {
                            ui.row().items_start()
                        } else {
                            ui.column()
                        };
                        row.w_fill().gap(12).children(|ui| {
                            ui.column().w_fill().gap(10).children(|ui| {
                                today_card(ui, &board.summary, zh);
                                board.totals_cards(ui, zh);
                            });
                            card(ui, |ui| {
                                window_head(ui, &mut board.remaining, zh);
                                let height = (ui.window_size().1 * 0.4).max(176.);
                                ui.scroll().w_fill().max_h(height).gap(8).children(|ui| {
                                    dates = windows(
                                        ui,
                                        agents,
                                        board.remaining,
                                        zh,
                                        saved,
                                        board.first_account.as_deref(),
                                    );
                                });
                            });
                        });
                        board.metrics(ui, zh, wide, agents);
                    });
            });
        });
        if close {
            board.open = false;
        }
        if let Some(dates) = dates {
            self.pref(SUBSCRIPTIONS, dates);
        }
        if refresh {
            self.fetch("agents.refresh", json!({}), "agents");
            self.read_usage_board();
        }
    }
}
impl Board {
    fn totals_cards(&self, ui: &mut Ui<'_>, zh: bool) {
        let tr = |cn, en| if zh { cn } else { en };
        let summary = &self.summary;
        let tokens = &summary.total;
        let n = total(tokens);
        let theme = ui.theme();
        let coverage = summary.priced.min(n) as f64 / n.max(1) as f64;
        let cache = (tokens.input > 0).then(|| tokens.cached_input as f64 / tokens.input as f64);
        let pct = cache.map_or_else(|| "—".into(), |share| format!("{:.1}%", share * 100.));
        let cost = if summary.priced == 0 {
            "—".into()
        } else {
            format!("${:.2}", summary.cost)
        };
        let metrics = [
            (
                tr("总用量", "Tokens"),
                short(n, zh),
                format!(
                    "{} {}  ·  {} {}",
                    tr("输入", "In"),
                    short(tokens.input, zh),
                    tr("输出", "Out"),
                    short(tokens.output, zh)
                ),
                Some("layers"),
                theme.accent,
                None,
            ),
            (
                tr("请求数", "Requests"),
                short(tokens.requests, zh),
                format!("{} {}", short(tokens.turns, zh), tr("轮对话", "turns")),
                Some("zap"),
                Color::hex(COLORS[1]),
                None,
            ),
            (
                tr("API 参考费用", "API cost estimate"),
                cost,
                format!(
                    "{} {:.1}% · {} tokens",
                    tr("估算覆盖", "Coverage"),
                    coverage * 100.,
                    short(summary.priced, zh),
                ),
                None,
                Color::hex(COLORS[3]),
                Some(coverage),
            ),
            (
                tr("缓存读取占比", "Cache share"),
                pct,
                format!(
                    "{} {} tokens",
                    tr("读取", "Read"),
                    short(tokens.cached_input, zh)
                ),
                Some("database"),
                Color::hex(COLORS[2]),
                Some(cache.unwrap_or(0.)),
            ),
        ];
        for pair in metrics.chunks(2) {
            ui.row().w_fill().gap(10).items_stretch().children(|ui| {
                for (name, value, note, icon, ink, share) in pair {
                    ui.column()
                        .w_fill()
                        .p(13)
                        .gap(7)
                        .rounded(13)
                        .bg(theme.surface.mix(*ink, 0.046))
                        .border(1, theme.border.mix(*ink, 0.22))
                        .children(|ui| {
                            ui.row().w_fill().items_center().gap(7).children(|ui| {
                                ui.row()
                                    .size(24, 24)
                                    .center()
                                    .rounded(7)
                                    .bg(ink.alpha(0.13))
                                    .children(|ui| {
                                        let mark_ink = theme.foreground.mix(*ink, 0.72);
                                        if let Some(icon) = icon {
                                            ui.image(&assets::icon_color_at(
                                                ui, icon, false, mark_ink, 14.,
                                            ))
                                            .size(14, 14);
                                        } else {
                                            ui.text("$")
                                                .text_size(14.)
                                                .font_semibold()
                                                .text_color(mark_ink);
                                        }
                                    });
                                ui.text(*name)
                                    .font_medium()
                                    .text_size(12.)
                                    .muted()
                                    .w_fill()
                                    .truncate();
                            });
                            ui.text(value)
                                .font_semibold()
                                .text_size(24.)
                                .tabular_nums(true)
                                .text_color(theme.foreground.mix(*ink, 0.28))
                                .w_fill()
                                .truncate();
                            ui.text(note)
                                .text_size(11.)
                                .muted()
                                .w_fill()
                                .truncate()
                                .tooltip(note);
                            if let Some(share) = share {
                                share_bar(ui, *share, *ink);
                            }
                        });
                }
            });
        }
    }

    fn metrics(&mut self, ui: &mut Ui<'_>, zh: bool, wide: bool, agents: &[arco_proto::AgentInfo]) {
        let tr = |cn, en| if zh { cn } else { en };
        let n = total(&self.summary.total);
        let row = if wide {
            ui.row().items_stretch()
        } else {
            ui.column()
        };
        row.w_fill().gap(12).children(|ui| {
            card(ui, |ui| {
                let peak = self.summary.peak;
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(if self.range == 0 {
                        tr("每小时用量", "Hourly tokens")
                    } else {
                        tr("每日用量", "Daily tokens")
                    })
                    .font_semibold()
                    .w_fill();
                    ui.text(format!("{} {}", tr("峰值", "Peak"), short(peak, zh)))
                        .muted()
                        .text_size(11.5);
                });
                ui.row().w_fill().gap(7).children(|ui| {
                    ui.column().w(39).h(156).justify_between().children(|ui| {
                        for mark in [peak, peak / 2, 0] {
                            ui.text(short(mark, zh))
                                .muted()
                                .text_size(10.5)
                                .tabular_nums(true);
                        }
                    });
                    ui.column()
                        .w_fill()
                        .children(|ui| bars(ui, &self.summary.series, peak, 156.));
                });
                ui.row().w_fill().pl(46).children(|ui| {
                    let today = self.range == 0;
                    ui.text(if today { "0h" } else { tr("起始", "Start") })
                        .muted()
                        .text_size(11.);
                    ui.spacer();
                    ui.text(if today { "23h" } else { tr("今天", "Today") })
                        .muted()
                        .text_size(11.);
                });
                let colors = token_colors(&ui.theme());
                ui.row()
                    .pl(46)
                    .w_fill()
                    .gap(12)
                    .items_center()
                    .flex_wrap()
                    .children(|ui| {
                        for (name, ink) in ["Input", "Cache", "Output"].into_iter().zip(colors) {
                            ui.row().gap(5).items_center().children(|ui| {
                                swatch(ui, ink);
                                ui.text(token_label(name, zh)).muted().text_size(11.);
                            });
                        }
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
                ui.text(tr("用量分布", "Usage breakdown")).font_semibold();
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
                let theme = ui.theme();
                let kind_colors = token_colors(&theme);
                let ink = |i: usize, key: &str| {
                    if self.group == 3 {
                        match key {
                            "Input" => kind_colors[0],
                            "Cache" => kind_colors[1],
                            "Output" => kind_colors[2],
                            _ => theme.muted_foreground,
                        }
                    } else {
                        COLORS
                            .get(i)
                            .copied()
                            .map_or(theme.muted_foreground, Color::hex)
                    }
                };
                let groups = &self.summary.groups;
                let mut slices = [(0., theme.muted_foreground); 7];
                let denom = n.max(1) as f64;
                let mut represented = 0;
                for (i, (key, value)) in groups.iter().take(6).enumerate() {
                    slices[i] = (*value as f64 / denom, ink(i, key));
                    represented += *value;
                }
                slices[6].0 = n.saturating_sub(represented) as f64 / denom;
                let layout = if wide {
                    ui.row().items_center()
                } else {
                    ui.column()
                };
                layout.w_fill().gap(12).children(|ui| {
                    let overview = if wide {
                        ui.column().w(126).items_center()
                    } else {
                        ui.row().w_fill().items_center()
                    };
                    overview
                        .p(8)
                        .gap(8)
                        .rounded(9)
                        .bg(theme.foreground.alpha(0.035))
                        .children(|ui| {
                            ui.stack().size(68, 68).center().children(|ui| {
                                ring(ui, 68., &slices);
                                ui.text(groups.len().to_string())
                                    .font_semibold()
                                    .text_size(14.)
                                    .tabular_nums(true);
                            });
                            let numbers = if wide {
                                ui.column().items_center()
                            } else {
                                ui.column().w_fill()
                            };
                            numbers.gap(3).children(|ui| {
                                ui.text(format!("{} tokens", short(n, zh)))
                                    .font_semibold()
                                    .text_size(if wide { 14. } else { 17. })
                                    .truncate();
                                ui.text(if zh {
                                    format!("按{}分布", labels[self.group])
                                } else {
                                    format!("By {}", labels[self.group].to_lowercase())
                                })
                                .muted()
                                .text_size(11.);
                            });
                        });
                    ui.scroll().w_fill().max_h(153.).gap(8).children(|ui| {
                        for (i, (name, value)) in groups.iter().enumerate() {
                            let color = ink(i, name);
                            let label = match self.group {
                                1 => name.rsplit(['/', '\\']).next().unwrap_or(name),
                                2 => agents
                                    .iter()
                                    .find(|agent| agent.id == *name)
                                    .map_or(name, |agent| &agent.name),
                                3 => token_label(name, zh),
                                _ => name.as_str(),
                            };
                            let share = *value as f64 / denom;
                            ui.column().w_fill().gap(3).children(|ui| {
                                ui.row().w_fill().items_center().gap(7).children(|ui| {
                                    swatch(ui, color);
                                    ui.text(label)
                                        .text_size(12.)
                                        .w_fill()
                                        .truncate()
                                        .tooltip(label);
                                    ui.text(short(*value, zh)).text_size(12.).tabular_nums(true);
                                    ui.text(format!("{:.1}%", share * 100.))
                                        .muted()
                                        .text_size(11.)
                                        .tabular_nums(true);
                                });
                                share_bar(ui, share, color);
                            });
                        }
                    });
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
                ui.row()
                    .w_fill()
                    .gap(10)
                    .items_center()
                    .flex_wrap()
                    .children(|ui| {
                        ui.text(format!(
                            "{} {streak}   ·   {} {} tokens",
                            tr("连续活跃天数", "Current streak"),
                            tr("活跃日均", "Daily average"),
                            short(days.iter().sum::<u64>() / active.max(1) as u64, zh)
                        ))
                        .muted()
                        .text_size(12.)
                        .w_fill()
                        .truncate();
                        let ink = ui.theme().accent;
                        let blank = ui.theme().foreground.alpha(0.075);
                        ui.row().gap(4).items_center().children(|ui| {
                            ui.text(tr("少", "Less")).muted().text_size(11.);
                            for color in [
                                blank,
                                ink.alpha(0.30),
                                ink.alpha(0.52),
                                ink.alpha(0.76),
                                ink,
                            ] {
                                swatch(ui, color);
                            }
                            ui.text(tr("多", "More")).muted().text_size(11.);
                        });
                    });
            });
        }
        ui.text(tr(
            "费用按当前公开 API 标准费率估算。覆盖率基于可计价的 token。缺少缓存写入明细的记录按普通输入计价。订阅费用以服务商账单为准。",
            "Estimates use current public standard API rates. Coverage counts tokens with usable prices. Records without cache-write details count those tokens as regular input. See the provider for subscription billing.",
        )).text_size(11.5).muted().w_fill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arco_proto::{
        RateLimit,
        rpc::{UsageEstimate, UsageRow},
    };
    fn fixture() -> Board {
        let mut b = Board::default();
        let models = [
            ("magpie", "claude/claude-opus-5-6"),
            ("codex", "gpt-6.3-astra"),
            ("codex", "gpt-6.2-sol"),
            ("magpie", "claude/claude-sonnet-5-6"),
            ("codex", "gpt-5.6-sol"),
        ];
        let rows = (1..389)
            .map(|i| {
                let input = ((i as u64 * 17) % 41) * 10762;
                let (agent, model) = models[i as usize % models.len()];
                UsageRow {
                    period: i,
                    agent_id: agent.into(),
                    model: Some(model.into()),
                    cwd: Some("D:/workspace".into()),
                    estimate: (i % 3 == 0).then_some(UsageEstimate {
                        tokens: input + 9152,
                        usd_nanos: 1_850_000_000,
                    }),
                    tokens: UsageTokens {
                        requests: 4,
                        turns: 2,
                        input,
                        output: 9152,
                        cached_input: input * (28 + (i as u64 * 19) % 44) / 100,
                        reasoning: 0,
                    },
                }
            })
            .collect();
        b.received(
            0,
            Ok(UsageSummary {
                rows,
                agents: vec!["codex".into(), "magpie".into()],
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
        assert!(b.summary.priced > 0 && b.summary.priced < total(&b.summary.total));
        assert_eq!(
            b.summary
                .series
                .iter()
                .copied()
                .map(TokenMix::total)
                .sum::<u64>(),
            b.summary.today
        );
        b.group = 3;
        b.rebuild();
        assert_eq!(
            b.summary
                .groups
                .iter()
                .map(|(_, count)| *count)
                .sum::<u64>(),
            b.summary.today
        );
        assert_eq!(
            TokenMix::of(&UsageTokens {
                input: 40,
                cached_input: 60,
                output: 9,
                ..Default::default()
            })
            .bands(),
            [0, 40, 9]
        );
        b.range = 1;
        b.rebuild();
        assert_eq!(b.summary.series.len(), 7);
        assert_eq!(b.summary.total.requests, 120);
        b.filter = "other".into();
        b.rebuild();
        assert_eq!(b.summary.total.requests, 0);
    }
    fn agent(id: &str, name: &str, limits: &[(&str, f64, Option<i64>)]) -> arco_proto::AgentInfo {
        let mut agent: arco_proto::AgentInfo = serde_json::from_value(json!({
            "id":id,"name":name,"kind":"acp","installed":true,
            "auth":{"state":"ok","methods":[]},
            "capabilities":{"imageInput":true,"midTurnInput":false,"resume":true,"listSessions":true}
        }))
        .unwrap();
        agent.rate_limits = limits
            .iter()
            .map(|&(label, used_percent, resets_at)| RateLimit {
                label: label.into(),
                used_percent,
                resets_at,
                detail: None,
            })
            .collect();
        agent
    }
    #[test]
    fn windows_go_by_model_group_and_length_and_start_again_at_their_reset() {
        let lines = |agent: &arco_proto::AgentInfo| -> Vec<(String, String, f64)> {
            limit_windows(agent, 1000)
                .iter()
                .map(|w| (w.scope.to_owned(), span_name(w.span, true), w.used))
                .collect()
        };
        let line = |scope: &str, span: &str, used| (scope.to_owned(), span.to_owned(), used);
        let magpie = [
            ("claude · 5h", 8., Some(1000)),
            ("claude · 7d · Fable", 3., Some(1001)),
            ("claude · 7d", 1., None),
        ];
        assert_eq!(
            lines(&agent("magpie", "Magpie", &magpie)),
            [
                line("", "7 天", 1.),
                line("", "7 天 · Fable", 3.),
                line("", "5 小时", 0.),
            ]
        );
        let codex = [
            ("Spark (5h)", 2., None),
            ("Spark (7d)", 4., None),
            ("codex (7d)", 16., None),
        ];
        assert_eq!(
            lines(&agent("codex-0123456789abcdef", "Work", &codex)),
            [
                line("", "7 天", 16.),
                line("Spark", "7 天", 4.),
                line("Spark", "5 小时", 2.),
            ]
        );
        let other = [("Credits (extra)", 120., None), ("90m", 5., None)];
        assert_eq!(
            lines(&agent("other", "Other", &other)),
            [line("", "90 分钟", 5.), line("", "Credits (extra)", 100.)]
        );
        assert_eq!(span_name("7d", false), "7d");
    }
    #[test]
    fn subscription_dates_follow_the_profile_and_sign_in_only() {
        let mut a = agent("codex", "Codex", &[("7d", 15., Some(1000))]);
        a.auth.email = Some("alice@example.invalid".into());
        let key = subscription_key(&a);
        a.name = "Renamed".into();
        a.rate_limits.clear();
        assert_eq!(key, subscription_key(&a));
        a.id = "codex-0123456789abcdef".into();
        assert_ne!(key, subscription_key(&a));
        a.id = "codex".into();
        a.auth.email = Some("bob@example.invalid".into());
        assert_ne!(key, subscription_key(&a));
        assert!(saved_date(&json!([2027, 2, 29])).is_none());
        assert_eq!(
            saved_date(&json!([2028, 2, 29])),
            cpui::Date::new(2028, 2, 29)
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_sidebar_ring_follows_the_selected_threads_account() {
        struct Footer(Conversation);
        impl cpui::App for Footer {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
                self.0.quota_button(ui);
            }
        }

        let mut app = crate::render_tests::conversation_fixture();
        let first = app.selected.clone();
        let account = "codex-0123456789abcdef";
        let second = format!("{account}:fixture");
        let mut thread = app.product.thread.clone().unwrap();
        thread.id.clone_from(&second);
        thread.agent_id = account.into();
        app.upsert(vec![thread]);
        app.product.agents = vec![agent("codex", "Codex", &[("5h", 15., None)])];
        let mut d = crate::test_driver::Driver::new(Footer(app));
        let first_ring = d.r.snapshot().pixels.clone();
        let second_account = agent(account, "Second account", &[("5h", 90., None)]);
        d.app.0.product.agents.push(second_account);
        d.frame();
        assert!(d.r.snapshot().pixels == first_ring);
        d.app.0.open(second);
        d.frame();
        assert!(d.r.snapshot().pixels != first_ring);
        d.app.0.open(first);
        d.frame();
        assert!(d.r.snapshot().pixels == first_ring);
    }

    #[cfg(windows)]
    #[test]
    fn quota_and_dashboard_preview() {
        struct Page(Conversation);
        impl cpui::App for Page {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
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
        let now = crate::wall_time::now_ms();
        let (soon, later) = (Some(now + 3 * HOUR), Some(now + 6 * DAY));
        let mut agents = vec![
            agent(
                "antigravity",
                "Antigravity",
                &[
                    ("Gemini Models (7d)", 8., later),
                    ("Gemini Models (5h)", 5., Some(now - HOUR)),
                    ("Claude and GPT models (7d)", 0., None),
                    ("Claude and GPT models (5h)", 0., None),
                ],
            ),
            agent("codex", "Codex", &[("codex (7d)", 86., later)]),
            agent(
                "magpie",
                "Magpie",
                &[
                    ("claude · 5h", 97., soon),
                    ("claude · 7d", 12., later),
                    ("claude · 7d · Fable", 0., later),
                ],
            ),
        ];
        agents[0].rate_limits_updated_at = Some(now - 3 * HOUR);
        agents[0].auth.account = Some("Google AI Ultra · 20x".into());
        agents[1].rate_limits_updated_at = Some(now);
        agents[1].auth.account = Some("ChatGPT Pro".into());
        let preview = |width, height, dark, zoom, name: &str, accounts| {
            let mut app = crate::render_tests::conversation_fixture();
            app.product.prefs = json!({"language":"zh"});
            app.product.usage_board = fixture();
            app.product.agents = accounts;
            let key = subscription_key(&app.product.agents[1]);
            app.product.prefs[SUBSCRIPTIONS] = json!({key: [2027, 3, 15]});
            let prefs = &app.product.prefs;
            let mut d = crate::test_driver::Driver {
                r: cpui::Offscreen::with_fonts(width, height, 1., &assets::fonts(prefs)).unwrap(),
                ctx: cpui::Context::new(assets::theme(prefs, dark)),
                app: Page(app),
            };
            d.ctx.set_zoom(zoom);
            for _ in 0..4 {
                d.frame();
            }
            d.click(cpui::accesskit::Role::Button, "套餐限额");
            for _ in 0..4 {
                d.frame();
            }
            crate::render_tests::save(&d.r, name);
            assert!(!d.nodes().iter().any(|(_, node)| {
                [node.label(), node.value()]
                    .into_iter()
                    .flatten()
                    .any(|s| s.contains("订阅到期") || s.contains("2027-03-15"))
            }));
            for text in ["ChatGPT Pro", "Google AI Ultra · 20x"] {
                assert!(
                    d.nodes().iter().any(|(_, node)| {
                        node.label() == Some(text) || node.value() == Some(text)
                    }),
                    "missing {text}"
                );
            }
            let button = d
                .node(cpui::accesskit::Role::Button, "在用量页打开")
                .bounds()
                .unwrap();
            assert!(
                button.x1 < width as f64 && button.y1 < height as f64,
                "{button:?}"
            );
            d
        };
        let mut four = agents.clone();
        four.insert(
            2,
            agent(
                "codex-0123456789abcdef",
                "Codex · Second account",
                &[("codex (7d)", 8., later)],
            ),
        );
        let mut popup = preview(460., 540., false, 1., "plan-popup-four", four);
        popup.click(cpui::accesskit::Role::RadioButton, "剩余");
        popup.frame();
        assert!(
            popup
                .nodes()
                .iter()
                .any(|(_, node)| { node.label() == Some("14%") || node.value() == Some("14%") })
        );
        crate::render_tests::save(&popup.r, "plan-popup-four-remaining");
        let first = popup
            .node(cpui::accesskit::Role::Button, "Codex")
            .bounds()
            .unwrap();
        let second = popup
            .node(cpui::accesskit::Role::Button, "Codex · Second account")
            .bounds()
            .unwrap();
        let antigravity = popup
            .node(cpui::accesskit::Role::Button, "Antigravity")
            .bounds()
            .unwrap();
        let magpie = popup
            .node(cpui::accesskit::Role::Button, "Magpie")
            .bounds()
            .unwrap();
        assert!((first.y0 - second.y0).abs() < 1. && first.x1 <= second.x0);
        assert!(antigravity.y1 < first.y0 && first.y1 < magpie.y0);
        // The ring and the numbers below the heading also open this account.
        popup.click_at((first.x0 as f32 + 16., first.y1 as f32 + 22.));
        for _ in 0..4 {
            popup.frame();
        }
        assert!(popup.app.0.product.usage_board.open);
        assert_eq!(
            popup.app.0.product.usage_board.first_account.as_deref(),
            Some("codex")
        );
        crate::render_tests::save(&popup.r, "usage-board-narrow");
        let mut dark = preview(1140., 920., true, 1., "plan-popup-dark", agents.clone());
        dark.click(cpui::accesskit::Role::Button, "在用量页打开");
        for _ in 0..4 {
            dark.frame();
        }
        crate::render_tests::save(&dark.r, "usage-board-dark");
        preview(420., 640., false, 1., "plan-popup-narrow", agents.clone());
        let mut d = preview(1140., 920., false, 1., "plan-popup", agents.clone());
        agents.push(agent(
            "codex-0123456789abcdef",
            "Work",
            &[
                ("codex (5h)", 35., soon),
                ("codex (7d)", 80., later),
                ("Spark (5h)", 12., soon),
                ("Spark (7d)", 95., later),
                ("Review (5h)", 100., soon),
                ("Review (7d)", 64., later),
            ],
        ));
        let mut many = preview(420., 840., true, 1.25, "plan-popup-many", agents);
        let foot = many
            .node(cpui::accesskit::Role::Button, "在用量页打开")
            .bounds()
            .unwrap();
        many.ctx.input.pointer = Some((foot.x0 as f32, foot.y0 as f32 - 40.));
        many.ctx.input.scroll = 2000.;
        many.frame();
        many.frame();
        let nodes = many.nodes();
        let percent = |text: &str| {
            nodes
                .iter()
                .find(|(_, node)| node.value() == Some(text) || node.label() == Some(text))
                .and_then(|(_, node)| node.bounds())
                .expect("visible percentage")
        };
        let last = percent("100%");
        let previous = percent("64%");
        assert!(
            (last.height() - previous.height()).abs() < 1.,
            "{last:?} {previous:?}"
        );
        assert!(last.y1 < foot.y0 && last.x1 <= foot.x1, "{last:?} {foot:?}");
        d.click(cpui::accesskit::Role::Button, "在用量页打开");
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.0.product.usage_board.open);
        crate::render_tests::save(&d.r, "usage-board");
        assert!(d.nodes().iter().any(|(_, node)| {
            node.label()
                .or(node.value())
                .is_some_and(|text| text.starts_with("估算覆盖 "))
        }));
        let labels = d.nodes();
        for label in ["非缓存输入", "缓存读取", "输出", "用量分布"] {
            assert!(
                labels
                    .iter()
                    .any(|(_, node)| node.label().or(node.value()) == Some(label)),
                "missing {label}"
            );
        }
        use crate::backend::{Backend, Command};
        let (backend, mut sent) = Backend::recording();
        d.app.0.backend = Some(backend);
        d.app.0.product.connected = true;
        d.click(cpui::accesskit::Role::Button, "刷新");
        let Command::Rpc(refresh_id, "agents.refresh", _) = sent.try_recv().unwrap() else {
            panic!("expected an agent refresh");
        };
        assert!(matches!(
            sent.try_recv(),
            Ok(Command::Rpc(_, "usage.summary", _))
        ));
        let mut refreshed_agents = d.app.0.product.agents.clone();
        refreshed_agents[1].rate_limits[0].used_percent = 61.;
        d.app
            .0
            .receive_reply(refresh_id, json!({"agents":refreshed_agents,"signIns":[]}));
        d.frame();
        assert!(
            d.nodes()
                .iter()
                .any(|(_, node)| { node.label() == Some("61%") || node.value() == Some("61%") })
        );
        let quota = d
            .node(cpui::accesskit::Role::RadioButton, "剩余")
            .bounds()
            .unwrap();
        assert!(quota.x1 < 1140. && quota.x0 > 540., "{quota:?}");
        let key = subscription_key(&d.app.0.product.agents[1]);
        assert_eq!(
            saved_date(&d.app.0.product.prefs[SUBSCRIPTIONS][&key]),
            cpui::Date::new(2027, 3, 15)
        );
        d.click(cpui::accesskit::Role::Button, "清除到期日");
        d.frame();
        assert_eq!(
            saved_date(&d.app.0.product.prefs[SUBSCRIPTIONS][&key]),
            None
        );
        let picker = d
            .nodes()
            .into_iter()
            .find(|(_, node)| node.label() == Some("Codex · 订阅到期"))
            .unwrap()
            .1;
        d.click_node(&picker);
        for _ in 0..4 {
            d.frame();
        }
        d.key(cpui::Key::Right);
        d.key(cpui::Key::Enter);
        d.frame();
        assert!(saved_date(&d.app.0.product.prefs[SUBSCRIPTIONS][&key]).is_some());
    }
}
