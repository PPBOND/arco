//! An agent's usage limits, as the agent reports them.
use super::*;

pub(super) fn limit_percent(used_percent: f64, used: bool) -> u32 {
    let value = if used {
        used_percent
    } else {
        100. - used_percent
    };
    if value.is_finite() {
        value.clamp(0., 100.).round() as u32
    } else {
        0
    }
}
// Return the label and the half-open interval over which rounding keeps it unchanged.
pub(super) fn limit_bucket(ms: i64) -> (&'static str, i64, i64, i64) {
    let minutes = (ms.saturating_add(30_000) / 60_000).max(1);
    let hours = (minutes + 30) / 60;
    let (key, count, lower, upper) = if minutes < 60 {
        ("time.minutes", minutes, minutes, minutes + 1)
    } else if hours < 24 {
        (
            "time.hours",
            hours,
            (hours * 60 - 30).max(60),
            hours * 60 + 30,
        )
    } else {
        let days = (hours + 12) / 24;
        (
            "time.days",
            days,
            ((days * 24 - 12) * 60 - 30).max(1410),
            (days * 24 + 12) * 60 - 30,
        )
    };
    let first = |m: i64| m.saturating_mul(60_000).saturating_sub(30_000);
    (
        key,
        count,
        if minutes == 1 { 1 } else { first(lower) },
        first(upper),
    )
}
pub(in crate::settings) fn limit_span(ms: i64) -> String {
    let (key, count, ..) = limit_bucket(ms);
    assets::t(key).replace("{n}", &count.to_string())
}

pub(super) fn next_limit_change(
    age: Option<i64>,
    remaining: impl Iterator<Item = i64>,
) -> Option<u64> {
    let age_delay = age.map(|ms| {
        if ms < 60_000 {
            60_000_i64.saturating_sub(ms)
        } else {
            limit_bucket(ms).3.saturating_sub(ms)
        }
    });
    remaining
        .filter(|&ms| ms > 0)
        .map(|ms| ms - limit_bucket(ms).2 + 1)
        .chain(age_delay)
        .min()
        .map(|ms| ms.clamp(1, 86_400_000) as u64)
}
pub(crate) fn limit_reset(reset: Option<i64>, now: i64) -> String {
    match reset {
        None => String::new(),
        Some(reset) if reset <= now => assets::t("usage.reset").into(),
        Some(reset) => {
            assets::t("usage.resetsIn").replace("{time}", &limit_span(reset.saturating_sub(now)))
        }
    }
}

fn limit_color(ui: &Ui<'_>, used_percent: f64) -> cpui::Color {
    if used_percent >= 100. {
        crate::work_header::token("errorForeground")
    } else if used_percent >= 80. {
        crate::work_header::token("warningForeground")
    } else {
        ui.theme().accent
    }
}

struct MeterLayout {
    width: f32,
    compact: bool,
    resets: bool,
}

impl Conversation {
    /// The limit that ends first, for a row of the list.
    pub(super) fn tightest_limit(&self, ui: &mut Ui<'_>, agent: &AgentInfo) {
        let limits = agent.rate_limits.iter();
        let Some(limit) = limits.max_by(|a, b| a.used_percent.total_cmp(&b.used_percent)) else {
            return;
        };
        let room = content_width(ui, 0.);
        if room < 430. * ui.theme().text_scale {
            return;
        }
        let used = self.product.prefs["usageDisplay"] == "used";
        let percent = limit_percent(limit.used_percent, used);
        let color = limit_color(ui, limit.used_percent);
        ui.column().w(112).gap(5).children(|ui| {
            ui.row().w_fill().gap(6).children(|ui| {
                ui.text(&limit.label)
                    .text_size(11.)
                    .line_height(14)
                    .muted()
                    .truncate()
                    .w_fill();
                let value = ui
                    .text(Self::usage_label(used, percent))
                    .text_size(11.)
                    .line_height(14)
                    .tabular_nums(true);
                if limit.used_percent >= 80. {
                    value.text_color(color);
                } else {
                    value.muted();
                }
            });
            let mut theme = ui.theme();
            theme.accent = color;
            ui.with_theme(theme, |ui| {
                ui.progress(f64::from(percent) / 100.).w_fill();
            });
        });
    }

    pub(super) fn agent_rate_limits(&self, ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo) {
        if !agent.installed || agent.rate_limits.is_empty() {
            return;
        }
        let now = crate::wall_time::now_ms();
        let used = self.product.prefs["usageDisplay"] == "used";
        // The reset column is kept only when a limit has a reset time, so the bars stay aligned.
        let resets = agent
            .rate_limits
            .iter()
            .any(|limit| limit.resets_at.is_some());
        let width = content_width(ui, 34.);
        let compact = width < (if resets { 470. } else { 350. }) * ui.theme().text_scale;
        let layout = MeterLayout {
            width,
            compact,
            resets,
        };
        ui.column()
            .w_fill()
            .gap(if compact { 9. } else { 7. })
            .children(|ui| {
                for (index, limit) in agent.rate_limits.iter().enumerate() {
                    ui.key(index, |ui| {
                        let color = limit_color(ui, limit.used_percent);
                        Self::rate_meter(ui, limit, color, used, now, &layout);
                    });
                }
                Self::rate_source(ui, agent, now);
            });
        if let Some(ms) = next_limit_change(
            agent
                .rate_limits_updated_at
                .map(|at| now.saturating_sub(at)),
            agent
                .rate_limits
                .iter()
                .filter_map(|r| r.resets_at.map(|at| at.saturating_sub(now))),
        ) {
            ui.request_repaint_after(std::time::Duration::from_millis(ms));
        }
    }

    fn rate_meter(
        ui: &mut Ui<'_>,
        limit: &arco_proto::RateLimit,
        color: cpui::Color,
        used: bool,
        now: i64,
        layout: &MeterLayout,
    ) {
        let MeterLayout {
            width,
            compact,
            resets,
        } = *layout;
        let percent = limit_percent(limit.used_percent, used);
        let meter = |ui: &mut Ui<'_>| {
            let mut theme = ui.theme();
            theme.accent = color;
            ui.with_theme(theme, |ui| {
                ui.progress(percent as f64 / 100.).w_fill();
            });
        };
        let value = Self::usage_label(used, percent);
        let reset = limit_reset(limit.resets_at, now);
        ui.row().w_fill().gap(10).items_center().children(|ui| {
            let title = ui
                .text(&limit.label)
                .text_sm()
                .truncate()
                .tooltip(&limit.label);
            if compact {
                title.w_fill();
            } else {
                title.w((width * 0.28).min(188.));
                meter(ui);
            }
            ui.text(&value)
                .text_sm()
                .tabular_nums(true)
                .text_align(cpui::Align::End)
                .when(!compact, |v| v.w(94))
                .when(limit.used_percent >= 80., |v| v.text_color(color));
            if resets && !compact {
                ui.text(&reset)
                    .text_sm()
                    .muted()
                    .w(112)
                    .truncate()
                    .text_align(cpui::Align::End)
                    .tooltip(&reset);
            }
        });
        Self::rate_details(ui, limit, compact, &reset, meter);
    }
    fn usage_label(used: bool, percent: u32) -> String {
        assets::t(if used {
            "usage.used"
        } else {
            "usage.remaining"
        })
        .replace("{n}", &percent.to_string())
    }
    fn rate_details(
        ui: &mut Ui<'_>,
        limit: &arco_proto::RateLimit,
        compact: bool,
        reset: &str,
        meter: impl FnOnce(&mut Ui<'_>),
    ) {
        if compact {
            meter(ui);
            if !reset.is_empty() {
                ui.text(reset).text_sm().muted().w_fill();
            }
        }
        if let Some(detail) = &limit.detail {
            ui.text(detail).text_sm().muted().w_fill();
        }
    }
    fn rate_source(ui: &mut Ui<'_>, agent: &arco_proto::AgentInfo, now: i64) {
        let mut metadata = Vec::new();
        if agent.rate_limits_external
            && let Some(source) = &agent.rate_limits_source
        {
            metadata.push(source.clone());
        }
        if let Some(updated) = agent.rate_limits_updated_at {
            let age = now.saturating_sub(updated);
            metadata.push(if age < 60_000 {
                assets::t("usage.updatedNow").into()
            } else {
                assets::t("usage.updated").replace("{time}", &limit_span(age))
            });
        }
        if !agent.rate_limits_external
            && let Some(provider) = &agent.auth.provider
        {
            metadata.push(assets::t("usage.viaLocal").replace("{provider}", provider));
        }
        if !metadata.is_empty() {
            ui.text(metadata.join(" · ")).text_sm().muted().w_fill();
        }
    }
}
