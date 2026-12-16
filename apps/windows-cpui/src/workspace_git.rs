use super::*;
use crate::git_history::{Lanes, ROW};
use arco_proto::rpc::GitLogScope;

#[path = "workspace_git/graph_tests.rs"]
#[cfg(test)]
mod graph_tests;
fn graph_row(ui: &mut Ui<'_>, row: &Value, shown: Lanes, merge: bool) {
    const COLORS: [u32; 8] = [
        0x3b82f6, 0xf59e0b, 0x10b981, 0xec4899, 0x8b5cf6, 0x06b6d4, 0xef4444, 0x84cc16,
    ];
    let width = shown.count as f32 * 12. + 4.;
    ui.canvas(width, ROW).paint(|p| {
        // Web `laneX`: lane 0 at 8px, 12px a lane.
        let x =
            |value: &Value| 8. + (value.as_u64().unwrap_or(0) as f32 - shown.start as f32) * 12.;
        for line in row["lines"].as_array().into_iter().flatten() {
            let color =
                Color::hex(COLORS[line["color"].as_u64().unwrap_or(0) as usize % COLORS.len()]);
            let (from, to) = match line["part"].as_str().unwrap_or("") {
                "top" => ((x(&line["from"]), 0.), (x(&row["lane"]), ROW / 2.)),
                "bottom" => ((x(&row["lane"]), ROW / 2.), (x(&line["to"]), ROW)),
                _ => ((x(&line["from"]), 0.), (x(&line["from"]), ROW)),
            };
            if (from.0 - to.0).abs() < 0.01 {
                p.line(from, to, 1.6, color);
                continue;
            }
            // Web's cubic with vertical ends, controls at 70% and 30% of the height, traced by
            // eight chords so no path is allocated per row.
            let rise = to.1 - from.1;
            let mut last = from;
            for step in 1..=8 {
                let t = step as f32 / 8.;
                let u = 1. - t;
                let (a, b, c, d) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                let next = (
                    (a + b) * from.0 + (c + d) * to.0,
                    from.1 + (b * 0.7 + c * 0.3 + d) * rise,
                );
                p.line(last, next, 1.6, color);
                last = next;
            }
        }
        let node = x(&row["lane"]);
        let color = Color::hex(COLORS[row["color"].as_u64().unwrap_or(0) as usize % COLORS.len()]);
        p.circle(
            (node, ROW / 2.),
            if merge { 3. } else { 3.5 },
            if merge { 1.6 } else { 3.5 },
            color,
        );
        if node < 0. {
            p.line((7., 10.), (3., 14.), 1.5, color);
            p.line((3., 14.), (7., 18.), 1.5, color);
        } else if node >= width {
            p.line((width - 7., 10.), (width - 3., 14.), 1.5, color);
            p.line((width - 3., 14.), (width - 7., 18.), 1.5, color);
        }
    });
}
/// How a commit's ref badges are laid out.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RefLayout {
    /// A narrow list row: the first ref and a "+N" badge.
    Compact,
    /// A wide list row: every ref, within 45% of the row.
    Line,
    /// The commit detail: every ref, wrapping.
    Wrap,
}
/// The most badges a commit detail draws before folding the rest into "+N".
const WRAPPED_REFS: usize = 64;
// Web RefLabels: `rounded border px-1 font-mono text-2xs leading-4` badges up to `max-w-40`.
fn ref_labels(ui: &mut Ui<'_>, refs: &Value, layout: RefLayout) {
    let refs = refs.as_array().map(Vec::as_slice).unwrap_or_default();
    if refs.is_empty() {
        return;
    }
    let available = ui.available_width();
    let mut budget = match layout {
        RefLayout::Compact => (available * 0.4).clamp(0., 80.),
        RefLayout::Line => available * 0.45,
        RefLayout::Wrap => available,
    };
    let shown = match layout {
        RefLayout::Compact => 1,
        RefLayout::Line => refs.len(),
        RefLayout::Wrap => refs.len().min(WRAPPED_REFS),
    };
    let font = cpui::Font::new(cpui::FontKind::Mono, ui.theme().text_size(11.));
    let more_border = ui.theme().border;
    let badges = |ui: &mut Ui<'_>| {
        let palette = assets::current_palette();
        let mut drawn = 0;
        for label in &refs[..shown] {
            // A wide row squeezes the badge that reaches 45% and drops the rest, as Web's
            // shrinking flex row clips them.
            if layout == RefLayout::Line && budget < 24. {
                break;
            }
            let name = label["name"].as_str().unwrap_or("");
            let fit = ui.font_system().measure(font, name).ceil() + 12.;
            let width = fit.min(160.).min(budget);
            if layout != RefLayout::Wrap {
                budget -= width + 4.;
            }
            drawn += 1;
            ref_badge(ui, label, name, width, &palette);
        }
        if layout != RefLayout::Line && refs.len() > drawn {
            more_refs(ui, refs, drawn, more_border);
        }
    };
    if layout == RefLayout::Wrap {
        ui.flow().w(available).gap(4).children(badges);
    } else {
        // List badges sit right before the subject, so the row fits them.
        ui.row().gap(4).items_center().children(badges);
    }
}

fn more_refs(ui: &mut Ui<'_>, refs: &[Value], drawn: usize, more_border: Color) {
    ui.row()
        .px(4)
        .border(1, more_border)
        .rounded(4)
        .children(|ui| {
            ui.text(format!("+{}", refs.len() - drawn))
                .text_size(11.)
                .line_height(16.)
                .muted()
                .tooltip(
                    refs.iter()
                        .filter_map(|r| r["name"].as_str())
                        .take(100)
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
        });
}

fn ref_badge(ui: &mut Ui<'_>, label: &Value, name: &str, width: f32, palette: &Value) {
    let (color, fill, border) = ref_style(palette, label["kind"].as_str().unwrap_or(""));
    let current = label["current"] == true;
    ui.column()
        .w(width)
        .px(4)
        .bg(fill)
        .border(
            1,
            if current {
                assets::color(&palette["info"]).alpha(0.6)
            } else {
                border
            },
        )
        .rounded(4)
        .children(|ui| {
            ui.text(name)
                .text_size(11.)
                .line_height(16.)
                .mono()
                .font_weight(if current {
                    cpui::FontWeight::SEMIBOLD
                } else {
                    cpui::FontWeight::NORMAL
                })
                .text_color(color)
                .truncate()
                .w_fill()
                .tooltip(name);
        });
}
/// Text, fill and border of a ref badge, as Web's `REF_STYLE`.
fn ref_style(palette: &Value, kind: &str) -> (Color, Color, Color) {
    let color = |name: &str| assets::color(&palette[name]);
    match kind {
        "head" | "branch" => (
            color("infoForeground"),
            color("info").alpha(0.1),
            color("info").alpha(0.4),
        ),
        "tag" => (
            color("warningForeground"),
            color("warningSurface"),
            color("warning").alpha(0.4),
        ),
        _ => (color("mutedForeground"), color("muted"), color("border")),
    }
}
fn counts(ui: &mut Ui<'_>, file: &Value) {
    let palette = assets::current_palette();
    if let Some(count) = file["additions"].as_u64() {
        let color = assets::color(&palette["diffAdditionForeground"]);
        ui.text(format!("+{count}"))
            .text_sm()
            .mono()
            .text_color(color);
    }
    if let Some(count) = file["deletions"].as_u64() {
        let color = assets::color(&palette["diffDeletionForeground"]);
        ui.text(format!("−{count}"))
            .text_sm()
            .mono()
            .text_color(color);
    }
}
fn stamp(seconds: i64) -> String {
    #[cfg(windows)]
    if let Some(time) = crate::tool_log::local_time(seconds.saturating_mul(1000)) {
        return format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            time.wYear, time.wMonth, time.wDay, time.wHour, time.wMinute, time.wSecond
        );
    }
    seconds.to_string()
}

#[path = "workspace_git/commits.rs"]
mod commits;
#[path = "workspace_git/history.rs"]
mod history;
use commits::*;
