//! Context, quota and output speed displays. These controls do not own provider state.
use crate::assets;
use cpui::Ui;

// Rate-limit windows are provider data. Keep them separate from the conversation budget.
fn quota_parts(label: &str) -> (&str, &str) {
    let s = label.trim();
    let duration = |x: &str| {
        let Some((unit, n)) = x.as_bytes().split_last() else {
            return false;
        };
        matches!(*unit, b'h' | b'd' | b'm' | b'w')
            && !n.is_empty()
            && n.iter().all(u8::is_ascii_digit)
    };
    if let Some((group, span)) = s.strip_suffix(')').and_then(|v| v.rsplit_once(" ("))
        && duration(span)
    {
        return (group.trim_end(), span);
    }
    ("", s)
}

pub(super) fn quota_card(
    ui: &mut Ui<'_>,
    limits: &[arco_proto::RateLimit],
    used: bool,
    zh: bool,
    width: f32,
) -> Option<bool> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_millis() as i64);
    let mut groups = Vec::<(&str, Vec<(&str, &arco_proto::RateLimit)>)>::new();
    for limit in limits {
        let (group, span) = quota_parts(&limit.label);
        if let Some((_, windows)) = groups.iter_mut().find(|(key, _)| *key == group) {
            windows.push((span, limit));
        } else {
            groups.push((group, vec![(span, limit)]));
        }
    }
    let mut view = used;
    let theme = ui.theme();
    let muted = theme.muted_foreground;
    let clock = assets::icon_color_at(ui, "history", false, muted, 12.);
    let height = (ui.window_size().1 - 148.).clamp(102., 330.);
    ui.column().w_fill().gap(7).children(|ui| {
        quota_view(ui, &mut view, zh);
        let card = QuotaCard {
            view,
            zh,
            clock: &clock,
            now,
        };
        ui.scroll().max_h(height).w_fill().gap(8).children(|ui| {
            for (index, (group, rows)) in groups.into_iter().enumerate() {
                if index > 0 {
                    ui.separator();
                }
                ui.column().w_fill().gap(4).children(|ui| {
                    quota_heading(ui, group, zh);
                    let columns =
                        if width >= 270. && rows.iter().all(|(s, _)| s.chars().count() <= 8) {
                            2
                        } else {
                            1
                        };
                    for chunk in rows.chunks(columns) {
                        let has_reset = chunk.iter().any(|(_, limit)| limit.resets_at.is_some());
                        ui.row().w_fill().gap(18).children(|ui| {
                            for &(span, limit) in chunk {
                                quota_window(ui, span, limit, &card, has_reset);
                            }
                        });
                    }
                });
            }
        });
    });
    (view != used).then_some(view)
}

struct QuotaCard<'a> {
    view: bool,
    zh: bool,
    clock: &'a cpui::Bitmap,
    now: i64,
}

fn quota_view(ui: &mut Ui<'_>, view: &mut bool, zh: bool) {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.text(tr("套餐额度", "Plan limits"))
            .font_medium()
            .text_size(13.);
        ui.spacer();
        let mut tabs = crate::settings::segmented_theme(ui);
        tabs.font_size = 11.;
        tabs.control_height = 24.;
        ui.with_theme(tabs, |ui| {
            ui.segmented(view)
                .aria_label(tr("额度显示方式", "Display limits as"))
                .children(|group| {
                    group.item(false, tr("剩余", "Left"));
                    group.item(true, tr("已用", "Used"));
                })
        });
    });
}
fn quota_heading(ui: &mut Ui<'_>, group: &str, zh: bool) {
    let theme = ui.theme();
    if !group.is_empty() {
        let heading = if zh {
            match group {
                "Gemini Models" | "Gemini models" => "Gemini 系列",
                "Claude and GPT models" | "Claude and GPT Models" => "Claude 和 GPT 系列",
                _ => group,
            }
        } else {
            group
        };
        ui.row().w_fill().gap(5).items_center().children(|ui| {
            let logos: &[&str] = match group {
                "Gemini Models" | "Gemini models" => &["gemini"],
                "Claude and GPT models" | "Claude and GPT Models" => &["claude", "codex"],
                _ => &[],
            };
            for id in logos {
                let logo = assets::icon_color_at(ui, id, true, theme.foreground, 14.);
                ui.image(&logo).size(14, 14);
            }
            ui.text(heading).font_medium().text_size(12.).w_fill();
        });
    }
}
fn quota_tint(limit: &arco_proto::RateLimit, dark: bool) -> cpui::Color {
    let fill = if limit.used_percent >= 100. {
        if dark { 0xfa7777 } else { 0xd84643 }
    } else if limit.used_percent >= 80. {
        if dark { 0xf3ba62 } else { 0xcc7a1a }
    } else if dark {
        0x72b6ff
    } else {
        0x4987ed
    };
    cpui::Color::hex(fill)
}
fn quota_track(ui: &mut Ui<'_>, value: f32, tint: cpui::Color) {
    let theme = ui.theme();
    // A static track uses only the current reported fraction.
    ui.canvas(cpui::Sizing::FILL, 4).paint(|p| {
        let (w, h) = p.size();
        p.rounded(
            cpui::Rect::new(0., 0., w, h),
            2.,
            theme.foreground.alpha(0.085),
        );
        if value > 0. {
            p.rounded(
                cpui::Rect::new(0., 0., (w * value / 100.).max(h).min(w), h),
                2.,
                tint,
            );
        }
    });
}
fn quota_window(
    ui: &mut Ui<'_>,
    span: &str,
    limit: &arco_proto::RateLimit,
    card: &QuotaCard<'_>,
    has_reset: bool,
) {
    let QuotaCard {
        view,
        zh,
        clock,
        now,
    } = *card;
    let theme = ui.theme();
    let tint = quota_tint(limit, theme.is_dark());
    let value = if view {
        limit.used_percent
    } else {
        100. - limit.used_percent
    }
    .clamp(0., 100.)
    .round();
    let window = if zh {
        match span {
            "7d" => "7 天",
            "5h" => "5 小时",
            "1d" => "1 天",
            "24h" => "24 小时",
            _ => span,
        }
    } else {
        span
    };
    ui.column().w_fill().gap(4).children(|ui| {
        ui.row().w_fill().items_center().gap(6).children(|ui| {
            ui.text(window).text_size(11.).muted().w_fill().truncate();
            ui.text(format!("{value:.0}%"))
                .text_size(13.)
                .font_medium()
                .text_color(if limit.used_percent >= 80. {
                    tint
                } else {
                    theme.foreground
                });
        });
        quota_track(ui, value as f32, tint);
        if has_reset {
            reset_label(ui, clock, limit, zh, now);
        }
        if let Some(detail) = limit.detail.as_deref().filter(|v| !v.is_empty()) {
            ui.text(detail).text_size(11.).muted().w_fill();
        }
    });
}
fn reset_label(
    ui: &mut Ui<'_>,
    clock: &cpui::Bitmap,
    limit: &arco_proto::RateLimit,
    zh: bool,
    now: i64,
) {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let reset = crate::settings::agents::limit_reset(limit.resets_at, now);
    ui.row().w_fill().items_center().gap(5).children(|ui| {
        ui.image(clock).size(12, 12);
        ui.text(if reset.is_empty() {
            tr("暂无重置时间", "No reset time")
        } else {
            reset.as_str()
        })
        .text_size(11.)
        .muted()
        .w_fill()
        .truncate();
    });
}

// Keep formatting the operands and building the details off the streaming path.
fn speed_card(ui: &mut Ui<'_>, speed: arco_proto::OutputSpeed, label: &str, hint: &str, zh: bool) {
    let theme = ui.theme();
    let tr = |cn, en| if zh { cn } else { en };
    let duration = speed_duration(speed);
    let (interval, note) = speed_description(speed.basis, hint, zh);
    let number = |ui: &mut Ui<'_>, caption: &str, value: &str| {
        ui.column().w_fill().gap(4).items_center().children(|ui| {
            ui.text(caption).text_size(12.).line_height(18.).muted();
            ui.text(value)
                .text_size(15.)
                .line_height(22.)
                .font_medium()
                .tabular_nums(true);
        });
    };
    ui.column().w_fill().gap(12).children(|ui| {
        ui.row().w_fill().items_center().gap(7).children(|ui| {
            let icon = assets::icon_color_at(ui, "output-speed", false, theme.accent, 18.);
            ui.image(&icon).size(18, 18);
            ui.text(tr("输出速度", "Output rate"))
                .text_size(14.)
                .font_medium();
            ui.spacer();
            ui.text(label)
                .text_size(15.)
                .font_medium()
                .tabular_nums(true);
        });
        ui.row()
            .w_fill()
            .items_center()
            .py(11)
            .px(8)
            .gap(6)
            .rounded(10)
            .bg(theme
                .foreground
                .alpha(if theme.is_dark() { 0.08 } else { 0.045 }))
            .children(|ui| {
                number(
                    ui,
                    tr("输出增量", "Output"),
                    &format!("{} tokens", speed.tokens),
                );
                ui.text("÷").text_size(19.).muted();
                number(ui, interval, &duration);
            });
        ui.text(note)
            .w_fill()
            .text_size(13.)
            .line_height(21.)
            .muted();
    });
}

fn speed_duration(speed: arco_proto::OutputSpeed) -> String {
    let elapsed = speed
        .elapsed_micros
        .map_or(speed.ms as f64 / 1000., |us| us as f64 / 1_000_000.);
    if elapsed < 0.001 {
        format!("{} µs", speed.elapsed_micros.unwrap_or_default())
    } else if elapsed < 1. {
        format!("{:.2} ms", elapsed * 1000.)
    } else {
        format!("{elapsed:.2} s")
    }
}

fn speed_description(
    basis: Option<arco_proto::OutputSpeedBasis>,
    hint: &str,
    zh: bool,
) -> (&'static str, &str) {
    use arco_proto::OutputSpeedBasis;
    let tr = |cn, en| if zh { cn } else { en };
    match basis {
        Some(OutputSpeedBasis::TurnAverage) => (
            tr("整轮耗时", "Full turn"),
            tr(
                "按整轮输出量估算，耗时包含等待和工具执行。",
                "Includes time spent waiting and running tools during the turn.",
            ),
        ),
        Some(OutputSpeedBasis::CounterWindow) => (
            tr("观测时长", "Sample time"),
            tr(
                "按原生计数的增量估算。输出量可能包含推理和工具参数。",
                "Based on observed counter changes. Output may include reasoning and tool arguments.",
            ),
        ),
        None => (tr("耗时", "Elapsed"), hint),
    }
}

pub(super) fn speed_meter(ui: &mut Ui<'_>, speed: arco_proto::OutputSpeed, rate: f64, zh: bool) {
    let hint = assets::t(match speed.basis {
        Some(arco_proto::OutputSpeedBasis::CounterWindow) => "composer.speedCounter",
        Some(arco_proto::OutputSpeedBasis::TurnAverage) => "composer.speedTurn",
        None if speed.approximate => "composer.speedApprox",
        None => "composer.speedStreamed",
    });
    let label = format!("{rate:.1} t/s");
    let gauge = assets::speed_icon(ui);
    let mut theme = ui.theme();
    theme.font_size_sm = 12.;
    theme.foreground = theme.muted_foreground;
    theme.control_height_sm = 24.;
    theme.spacing = 4.;
    let trigger = ui.with_theme(theme, |ui| {
        ui.button(&label)
            .icon(&gauge)
            .icon_size(16.)
            .small()
            .ghost()
            .response()
    });
    ui.aria_description(&trigger, hint);
    let width = (ui.window_size().0 - 32.)
        .min(320. * theme.text_scale)
        .max(200.);
    let card = ui
        .popover(&trigger)
        .side(cpui::Side::Top)
        .align(cpui::Align::End)
        .w(width)
        .compact()
        .dialog(&label)
        .children(|ui| {
            ui.column()
                .w_fill()
                .p(16)
                .children(|ui| speed_card(ui, speed, &label, hint, zh));
        });
    if card.is_none() {
        ui.hover_card(&trigger)
            .side(cpui::Side::Top)
            .align(cpui::Align::End)
            .w(width)
            .children(|ui| speed_card(ui, speed, &label, hint, zh));
    }
}

/// Match the bar to the displayed percentage. Return its anchor for the quota card.
/// The context ring keeps its independent text tooltip.
pub(super) fn usage_meter(
    ui: &mut Ui<'_>,
    used: f32,
    color: cpui::Color,
    bar: bool,
    value: &str,
    label: &str,
    tip: &str,
) -> Option<cpui::Response> {
    let palette = assets::current_palette();
    let hover = assets::color(&palette["accent"]);
    let track = assets::color(&palette["border"]);
    let muted = ui.theme().muted_foreground;
    let size = ui.theme().text_size(12.);
    let font = cpui::Font::ui(size).weight(cpui::FontWeight::MEDIUM);
    let value_width = ui.font_system().measure(font, value);
    let icon = if bar { 19. } else { 12. };
    // px-1.5 on both sides, the icon and a 4-pixel gap after it.
    let width = (12. + icon + 4. + value_width).ceil() + 1.;
    let used = used.clamp(0., 1.);
    let mut meter = None;
    ui.row().w(width).children(|ui| {
        meter = Some(ui.action_row(label, None, |ui, response| {
            let background = if response.hovered() {
                hover
            } else {
                hover.alpha(0.)
            };
            ui.row()
                .w_fill()
                .h(24)
                .px(6)
                .gap(4)
                .items_center()
                .rounded(6)
                .bg(background)
                .children(|ui| {
                    if bar {
                        draw_bars(ui, used, color, muted, track);
                    } else {
                        draw_ring(ui, used, color, track);
                    }
                    ui.text(value)
                        .text_size(12.)
                        .font_medium()
                        .tabular_nums(true)
                        .text_color(muted);
                });
        }));
    });
    if bar {
        return meter;
    }
    if let Some(meter) = meter {
        context_details(ui, &meter, tip, label);
    }
    None
}

fn draw_bars(
    ui: &mut Ui<'_>,
    used: f32,
    color: cpui::Color,
    muted: cpui::Color,
    track: cpui::Color,
) {
    ui.canvas(19, 12).paint(|p| {
        let ink = if used > 0. && color == muted {
            cpui::Color::hex(if p.theme().is_dark() {
                0x55c6a3
            } else {
                0x119170
            })
        } else {
            color
        };
        for i in 0..4 {
            let x = i as f32 * 5.;
            let fill = (4. * used - i as f32).clamp(0., 1.);
            p.rounded(cpui::Rect::new(x, 2., 3.5, 8.), 1.5, track);
            if fill > 0. {
                p.rounded(cpui::Rect::new(x, 2., (3.5 * fill).max(1.), 8.), 1.5, ink);
            }
        }
    });
}
fn draw_ring(ui: &mut Ui<'_>, used: f32, color: cpui::Color, track: cpui::Color) {
    ui.canvas(12, 12).paint(|p| {
        p.circle((6., 6.), 4.5, 1.5, track);
        let angle = |at: f32| at.min(used) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let point = |a: f32| (6. + a.cos() * 4.5, 6. + a.sin() * 4.5);
        let mut start = point(angle(0.));
        for step in 0..(used * 40.).ceil() as usize {
            let end = point(angle((step + 1) as f32 / 40.));
            p.line(start, end, 1.5, color);
            start = end;
        }
    });
}
fn context_details(ui: &mut Ui<'_>, meter: &cpui::Response, tip: &str, label: &str) {
    ui.tooltip(meter, tip);
    // Clicked or pressed, the details stay open, for touch and the keyboard.
    ui.popover(meter)
        .side(cpui::Side::Top)
        .align(cpui::Align::End)
        .w(260)
        .compact()
        .dialog(label)
        .children(|ui| {
            ui.column().w_fill().px(12).py(8).children(|ui| {
                ui.text(tip).text_size(12.).w_fill();
            });
        });
}
