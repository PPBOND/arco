//! The workflow canvas: cards in rows by longest path, forward lines, and red send-back lines
//! with a badge per edge. The same layout as the browser client's `layout.ts`.

use std::collections::HashMap;

use arco_proto::rpc::{
    WorkflowRun, WorkflowStep, WorkflowStepKind, WorkflowStepState, WorkflowStepStatus,
};
use cpui::{Color, LineCap, Path, StrokeStyle, Ui};

use crate::assets;

mod gesture;
pub(super) use gesture::{Edit, Gesture};

const COL_GAP: f32 = 48.;
const TOP: f32 = 82.;
const WRAPPED_HEIGHT: f32 = 167.;

pub(super) fn board(theme: &cpui::Theme) -> Color {
    if theme.is_dark() {
        Color::hex(0x101013)
    } else {
        Color::hex(0xf5f5f7)
    }
}

fn well(theme: &cpui::Theme) -> Color {
    if theme.is_dark() {
        Color::hex(0x313136)
    } else {
        Color::hex(0xf5f5f8)
    }
}

pub(super) fn mark(ui: &mut Ui<'_>, agent: Option<&str>) {
    sized_mark(ui, agent, 26.);
}

pub(super) fn sized_mark(ui: &mut Ui<'_>, agent: Option<&str>, size: f32) {
    let theme = ui.theme();
    let ink = match agent {
        Some("codex") => Color::hex(0x10a37f),
        Some("claude") => Color::hex(0xd96743),
        Some(_) => theme.foreground,
        None => Color::hex(0xffffff),
    };
    let glyph = (size * 0.65).round();
    let icon = assets::icon_color_at(ui, agent.unwrap_or("hand"), agent.is_some(), ink, glyph);
    let bg = if agent.is_some() {
        theme.surface
    } else {
        Color::hex(0xff9500)
    };
    ui.row()
        .w(size)
        .h(size)
        .rounded((size * 0.31).round())
        .bg(bg)
        .border(1, theme.foreground.alpha(0.06))
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.image(&icon).size(glyph, glyph);
        });
}

pub(crate) fn display_model(id: &str) -> String {
    let family = match id {
        "codex" => "Codex",
        "claude" => "Claude",
        "opus" => "Claude Opus",
        "sonnet" => "Claude Sonnet",
        "haiku" => "Claude Haiku",
        _ if id.starts_with("gpt-") || id.starts_with("claude-") => {
            return id
                .split('-')
                .map(|word| match word {
                    "gpt" => "GPT".to_owned(),
                    _ => first_upper(word),
                })
                .collect::<Vec<_>>()
                .join(" ")
                .replacen("GPT ", "GPT-", 1);
        }
        _ => id,
    };
    family.to_owned()
}

pub(super) fn first_upper(value: &str) -> String {
    let mut chars = value.chars();
    chars.next().map_or_else(String::new, |c| {
        format!("{}{}", c.to_uppercase(), chars.as_str())
    })
}

#[derive(Clone, Copy)]
pub(super) struct Box {
    index: usize,
    root: bool,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Box {
    fn cx(self) -> f32 {
        self.x + self.w / 2.
    }
    fn cy(self) -> f32 {
        self.y + self.h / 2.
    }
}

pub(super) struct Layout<'a> {
    boxes: HashMap<&'a str, Box>,
    start_x: f32,
    row_gap: f32,
    width: f32,
    height: f32,
}

/// Rows by longest path along `next`, so a merge sits below all of its branches.
/// Ranks follow dependency edges only. Return edges never create stages.
pub(super) fn stages(steps: &[WorkflowStep]) -> Vec<Vec<usize>> {
    let mut rank: HashMap<&str, usize> = steps.iter().map(|s| (s.id.as_str(), 0)).collect();
    // `next` is acyclic (the core checks it), so steps.len() passes settle every rank.
    for _ in 0..steps.len() {
        let mut changed = false;
        for step in steps {
            let from = rank[step.id.as_str()];
            for next in &step.next {
                if let Some(at) = rank.get_mut(next.as_str())
                    && *at < from + 1
                {
                    *at = from + 1;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    let rows = rank.values().copied().max().map_or(0, |r| r + 1);
    let mut by_row: Vec<Vec<usize>> = vec![Vec::new(); rows];
    for (index, step) in steps.iter().enumerate() {
        by_row[rank[step.id.as_str()]].push(index);
    }
    by_row
}

pub(super) fn layout<'a>(
    steps: &'a [WorkflowStep],
    run: Option<&WorkflowRun>,
    available: f32,
) -> Layout<'a> {
    let by_row = stages(steps);
    let widest = by_row.iter().map(Vec::len).max().unwrap_or(1).max(1) as f32;
    // Reserve the outer lanes before sizing the cards. On smaller canvases the
    // badges sit in the row gap, so the inspector never covers the second branch.
    let gap = if available < 790. { 38. } else { COL_GAP };
    let card_w = ((available - 112. - (widest - 1.) * gap) / widest).clamp(218., 296.);
    let width = available.max(widest * card_w + (widest - 1.) * gap + 104.);
    // The live view reserves a bottom bar for decisions and stop controls.
    let row_gap = if run.is_some() { 42. } else { 54. };
    let mut boxes = HashMap::new();
    let mut right = width;
    let mut bottom = TOP;
    let mut y = TOP;
    for row_steps in by_row {
        let count = row_steps.len() as f32;
        let span = count * card_w + (count - 1.).max(0.) * gap;
        let mut row_height: f32 = 0.;
        for (column, &index) in row_steps.iter().enumerate() {
            let step = &steps[index];
            let x = (width - span) / 2. + column as f32 * (card_w + gap);
            let state = run.and_then(|r| super::step_state(r, index, step));
            let h = match state.map(|s| s.status) {
                Some(WorkflowStepStatus::NeedsAttention)
                    if run.is_some_and(|r| {
                        r.attention.iter().any(|a| {
                            a.step_id == step.id
                                && a.remedy == arco_proto::rpc::WorkflowRemedy::Decide
                        })
                    }) =>
                {
                    if step.send_back.len() > 1 {
                        262.
                    } else {
                        230.
                    }
                }
                Some(WorkflowStepStatus::AwaitingDecision) if !step.send_back.is_empty() => {
                    if step.send_back.len() > 1 { 246. } else { 210. }
                }
                Some(WorkflowStepStatus::NeedsAttention) => 178.,
                Some(
                    WorkflowStepStatus::Running
                    | WorkflowStepStatus::Queued
                    | WorkflowStepStatus::AwaitingDecision
                    | WorkflowStepStatus::AwaitingInput,
                ) => 158.,
                None if card_w < 280. => WRAPPED_HEIGHT,
                _ => 148.,
            };
            let h = if run.is_none() { h + 10. } else { h };
            let (x, card_y) = if step.y > 0. {
                let x = (step.x as f32).clamp(40., 12000.);
                let y = (step.y as f32).clamp(TOP, 16000.);
                right = right.max(x + card_w + 50.);
                bottom = bottom.max(y + h + row_gap);
                (x, y)
            } else {
                (x, y)
            };
            boxes.insert(
                step.id.as_str(),
                Box {
                    index,
                    x,
                    y: card_y,
                    w: card_w,
                    h,
                    root: y == TOP,
                },
            );
            row_height = row_height.max(h);
        }
        y += row_height + row_gap;
    }
    Layout {
        start_x: width / 2.,
        boxes,
        row_gap,
        width: right,
        height: y.max(bottom),
    }
}

/// What the user did on the canvas this frame.
pub(super) enum Hit {
    Card(String),
    Limit(String, u32),
    Edit(Edit),
}

struct Back<'s> {
    from: &'s WorkflowStep,
    target: &'s str,
    to: Box,
    from_box: Box,
    control: f32,
    left: bool,
}

pub(super) struct Canvas<'a> {
    pub steps: &'a [WorkflowStep],
    pub run: Option<&'a WorkflowRun>,
    pub selected: Option<&'a str>,
    pub reveal: bool,
    pub editing: bool,
    pub connected: bool,
}

impl Canvas<'_> {
    /// Draws the canvas and returns what was clicked. `extra` adds buttons under a card.
    pub(super) fn show(
        &self,
        ui: &mut Ui<'_>,
        hits: &mut Vec<Hit>,
        mut gesture: Option<&mut Gesture>,
        mut extra: impl FnMut(&mut Ui<'_>, &WorkflowStep, &WorkflowStepState),
    ) {
        let mut layout = layout(self.steps, self.run, ui.available_width());
        if let Some(g) = gesture.as_deref_mut() {
            g.update(ui, &mut layout, hits);
        }
        let backs = self.backs(&layout);
        let theme = ui.theme();
        let idle = if theme.is_dark() {
            Color::hex(0x636369)
        } else {
            Color::hex(0xc6c6ce)
        };
        let danger = Color::hex(0xff3b30);
        ui.column().w(layout.width).h(layout.height).children(|ui| {
            let surface = ui.canvas(layout.width, layout.height).paint(|p| {
                let dot = theme.foreground.alpha(0.075);
                // One dashed stroke per row keeps the number of draw commands bounded.
                for y in (11..layout.height as usize).step_by(22) {
                    let mut row = Path::new();
                    row.move_to(11., y as f32).line_to(layout.width, y as f32);
                    p.stroke_path(&row, StrokeStyle::new(1.35).dash(&[1.35, 20.65], 0.), dot);
                }
                self.paint_edges(p, &layout, &backs, idle, theme.success, danger);
                for b in layout.boxes.values().filter(|b| b.root) {
                    let cx = layout.start_x;
                    let mut path = Path::new();
                    path.move_to(cx, 42.)
                        .cubic_to(cx, 66., b.cx(), 58., b.cx(), b.y - 4.);
                    p.stroke_path(&path, StrokeStyle::new(1.6), idle);
                    arrow(p, (b.cx(), b.y - 4.), (0., 1.), idle);
                }
                if let Some(g) = gesture.as_deref() {
                    g.paint(p, &layout, theme.accent, danger);
                }
            });
            if let Some(g) = gesture.as_deref_mut() {
                g.origin = (surface.rect().x, surface.rect().y);
                if surface.clicked() {
                    g.actions = false;
                    g.pick = None;
                    ui.request_repaint();
                }
            }
            ui.row()
                .absolute()
                .top(8)
                .left(layout.start_x - 66.)
                .w(132)
                .h(34)
                .rounded_full()
                .bg(theme.surface)
                .border(1, theme.foreground.alpha(0.1))
                .shadow(10, 3, Color::hex(0).alpha(0.07))
                .items_center()
                .justify_center()
                .gap(6)
                .children(|ui| {
                    ui.text("▶").text_size(10.);
                    ui.text(assets::t("workflow.start"))
                        .text_size(12.)
                        .font_semibold();
                });
            for step in self.steps {
                let at = layout.boxes[step.id.as_str()];
                self.card(ui, step, at, hits, gesture.as_deref_mut(), &mut extra);
                for y in [at.y, at.y + at.h] {
                    if y == at.y || (!self.editing && !step.next.is_empty()) {
                        ui.row()
                            .absolute()
                            .left(at.cx() - 3.5)
                            .top(y - 3.5)
                            .w(7)
                            .h(7)
                            .rounded_full()
                            .bg(theme.surface)
                            .border(1.5, idle)
                            .children(|_| {});
                    }
                }
                if let Some(g) = gesture.as_deref_mut() {
                    g.ports(ui, step, at, self.selected == Some(&step.id), hits);
                }
            }
            for back in &backs {
                ui.key(
                    (
                        self.run.map(|run| run.id.as_str()),
                        &back.from.id,
                        back.target,
                    ),
                    |ui| self.badge(ui, &layout, back, hits),
                );
            }
        });
    }

    fn backs<'s>(&'s self, layout: &Layout<'_>) -> Vec<Back<'s>> {
        let (mut left_lanes, mut right_lanes) = (0, 0);
        let mut backs = Vec::new();
        for step in self.steps {
            for target in &step.send_back {
                let (Some(&from_box), Some(&to)) = (
                    layout.boxes.get(step.id.as_str()),
                    layout.boxes.get(target.as_str()),
                ) else {
                    continue;
                };
                let left = (from_box.cx() + to.cx()) / 2. < layout.width / 2.;
                let lane = if left {
                    &mut left_lanes
                } else {
                    &mut right_lanes
                };
                backs.push(Back {
                    from: step,
                    target,
                    to,
                    from_box,
                    control: Self::back_control(layout, from_box, to, left, *lane),
                    left,
                });
                *lane += 1;
            }
        }
        backs
    }

    /// The control x of a send-back curve, outside every card between its two ends.
    fn back_control(layout: &Layout<'_>, from: Box, to: Box, left: bool, lane: usize) -> f32 {
        let top = from.y.min(to.y);
        let bottom = (from.y + from.h).max(to.y + to.h);
        let between = layout
            .boxes
            .values()
            .filter(|b| b.y + b.h >= top && b.y <= bottom);
        let lane = lane as f32 * 16.;
        if left {
            between.map(|b| b.x).fold(f32::MAX, f32::min) - 56. - lane
        } else {
            between.map(|b| b.x + b.w).fold(f32::MIN, f32::max) + 56. + lane
        }
    }

    fn back_ends(back: &Back<'_>) -> ((f32, f32), (f32, f32)) {
        let sx = if back.left {
            back.from_box.x
        } else {
            back.from_box.x + back.from_box.w
        };
        let tx = if back.left {
            back.to.x
        } else {
            back.to.x + back.to.w
        };
        ((sx, back.from_box.cy() + 12.), (tx, back.to.cy() - 12.))
    }

    fn paint_edges(
        &self,
        p: &mut cpui::Painter<'_>,
        layout: &Layout<'_>,
        backs: &[Back<'_>],
        idle: Color,
        done: Color,
        danger: Color,
    ) {
        for step in self.steps {
            let from = layout.boxes[step.id.as_str()];
            let finished = self
                .run
                .and_then(|run| super::step_state(run, from.index, step))
                .is_some_and(|s| s.status == WorkflowStepStatus::Done);
            for next in &step.next {
                let Some(&to) = layout.boxes.get(next.as_str()) else {
                    continue;
                };
                let (x1, y1, x2, y2) = (from.cx(), from.y + from.h, to.cx(), to.y - 4.);
                let bend = ((y2 - y1) * 0.55).max(28.);
                let mut path = Path::new();
                path.move_to(x1, y1)
                    .cubic_to(x1, y1 + bend, x2, y2 - bend, x2, y2);
                let color = if finished { done.alpha(0.8) } else { idle };
                p.stroke_path(
                    &path,
                    StrokeStyle::new(if finished { 2. } else { 1.6 }).cap(LineCap::Round),
                    color,
                );
                arrow(p, (x2, y2), (0., 1.), color);
            }
        }
        let dashes = [5., 5.];
        for back in backs {
            let control = back.control;
            let ((sx, sy), (tx, ty)) = Self::back_ends(back);
            let mut path = Path::new();
            path.move_to(sx, sy)
                .cubic_to(control, sy, control, ty, tx, ty);
            let focused = self
                .selected
                .is_some_and(|s| s == back.from.id || s == back.target);
            let color = danger.alpha(if focused { 0.9 } else { 0.5 });
            p.stroke_path(
                &path,
                StrokeStyle::new(if focused { 2. } else { 1.5 }).dash(&dashes, 0.),
                color,
            );
            arrow(p, (tx, ty), (if back.left { 1. } else { -1. }, 0.), color);
        }
    }

    fn badge(&self, ui: &mut Ui<'_>, layout: &Layout<'_>, back: &Back<'_>, hits: &mut Vec<Hit>) {
        let control = back.control;
        let ((sx, sy), (tx, ty)) = Self::back_ends(back);
        let x = 0.125 * sx + 0.75 * control + 0.125 * tx;
        let y = (sy + ty) / 2.;
        let target = back.target;
        // A custom team's return budget belongs to the source step across all its targets.
        let step_used = self
            .run
            .and_then(|run| super::step_state(run, back.from_box.index, back.from))
            .map_or(0, |s| s.send_back_used);
        let used = self.run.map_or(0, |run| {
            if run.team.is_some() && !super::uses_team_route(run) {
                step_used
            } else {
                run.send_backs
                    .get(&format!("{}>{target}", back.from.id))
                    .copied()
                    .unwrap_or(0)
            }
        });
        let limit = back.from.send_back_limit;
        let draft = ui.local_mut("limit-draft", || None::<(String, bool)>, Option::take);
        let width = if draft.is_some() || limit == 100 {
            124.
        } else if limit > 5 {
            100.
        } else {
            88. + limit as f32 * 7.
        } + if assets::t("workflow.back").chars().count() > 4 {
            28.
        } else {
            0.
        };
        let outer = if back.left { x - width - 6. } else { x + 6. };
        let clamped = outer.clamp(8., layout.width - width - 8.);
        let mut left = clamped;
        let y = if clamped != outer {
            if back.to.x > back.to.w && layout.width - back.to.x - back.to.w > back.to.w {
                left = back.to.cx() - width / 2.;
            }
            layout
                .boxes
                .values()
                .filter(|b| b.y == back.to.y)
                .map(|b| b.y + b.h)
                .fold(0., f32::max)
                + layout.row_gap * 0.5
        } else {
            y
        };
        let theme = ui.theme();
        let label = format!("{used}/{limit}");
        let ended = self.run.is_some_and(|r| {
            matches!(
                r.status,
                arco_proto::rpc::WorkflowRunStatus::Done
                    | arco_proto::rpc::WorkflowRunStatus::Stopped
            )
        });
        if let Some((mut text, first)) = draft
            && !ended
        {
            let min = step_used;
            let enabled = self.editing || self.connected;
            let mut done = ui.take_key(cpui::Key::Escape);
            let (_, row) = ui
                .row()
                .absolute()
                .left(left)
                .top(y - 15.)
                .w(width)
                .h(30)
                .rounded_full()
                .items_center()
                .pl(7)
                .pr(3)
                .gap(4)
                .bg(theme.surface)
                .border(1, theme.accent.alpha(0.55))
                .shadow_sm()
                .children_with_response(|ui| {
                    gesture::badge_icon(ui, theme.danger);
                    ui.text(format_args!("{used} /"))
                        .text_size(12.)
                        .muted()
                        .tabular_nums(true);
                    let field = ui
                        .text_input(&mut text)
                        .aria_label(assets::t("workflow.sendBackLimit"))
                        .unframed()
                        .small()
                        .w_fill()
                        .response();
                    if first {
                        ui.focus(&field);
                        ui.select_text(&field, 0..text.len());
                    }
                    let value = text.parse::<u32>().ok().filter(|v| {
                        text.bytes().all(|b| b.is_ascii_digit())
                            && (min..=arco_proto::rpc::MAX_SEND_BACK_LIMIT).contains(v)
                    });
                    let ok = enabled && value.is_some();
                    let icon = assets::icon_color_at(
                        ui,
                        "check",
                        false,
                        if ok {
                            theme.accent
                        } else {
                            theme.muted_foreground
                        },
                        15.,
                    );
                    let label = assets::t("common.confirm");
                    let paused = self.run.is_some_and(|r| {
                        r.attention.iter().any(|a| {
                            a.step_id == back.from.id
                                && a.remedy == arco_proto::rpc::WorkflowRemedy::RaiseLimit
                        })
                    });
                    let confirm = ui
                        .button(label)
                        .small()
                        .icon(&icon)
                        .icon_size(15.)
                        .icon_only()
                        .tooltip(if paused {
                            assets::t("workflow.limitPaused")
                        } else {
                            label
                        })
                        .ghost()
                        .disabled(!ok)
                        .response();
                    if !done && ok && (field.submitted() || confirm.clicked()) {
                        if let Some(n) = value
                            && n != limit
                        {
                            hits.push(Hit::Limit(back.from.id.clone(), n));
                        }
                        done = true;
                    }
                    if !enabled {
                        ui.tooltip(&field, assets::t("native.reconnecting"));
                    }
                    if value.is_none() {
                        ui.column()
                            .absolute()
                            .top(32)
                            .left(22)
                            .w(width - 44.)
                            .rounded(8)
                            .bg(theme.surface)
                            .items_center()
                            .children(|ui| {
                                ui.text(format!(
                                    "{min} – {}",
                                    arco_proto::rpc::MAX_SEND_BACK_LIMIT
                                ))
                                .text_size(11.)
                                .text_color(theme.danger);
                            });
                    }
                });
            let outside = ui.input().pressed
                && ui
                    .pointer()
                    .is_some_and(|(x, y)| !row.rect().contains(x, y));
            if done || outside {
                ui.request_repaint();
            } else {
                ui.local_mut("limit-draft", || None, |slot| *slot = Some((text, false)));
            }
            return;
        }
        let clicked = ui
            .column()
            .absolute()
            .left(left)
            .top(y - 11.)
            .w(width)
            .h(22)
            .disabled(ended)
            .children(|ui| {
                let response = ui.action_row(&label, None, |ui, _| {
                    ui.row()
                        .w_fill()
                        .h(22)
                        .px(6)
                        .gap(4)
                        .items_center()
                        .rounded(11)
                        .bg(theme.surface)
                        .border(1, theme.foreground.alpha(0.09))
                        .shadow(6, 2, Color::hex(0).alpha(0.07))
                        .children(|ui| {
                            gesture::badge_icon(ui, theme.danger);
                            ui.text(assets::t("workflow.back"))
                                .text_size(10.5)
                                .font_medium();
                            used_meter(ui, used, limit, theme.danger);
                            ui.text(&label)
                                .text_size(11.)
                                .tabular_nums(true)
                                .text_color(if used > 0 {
                                    theme.danger
                                } else {
                                    theme.muted_foreground
                                });
                        });
                });
                if ended {
                    return false;
                }
                ui.tooltip(
                    &response,
                    &assets::t("workflow.backBadgeTitle")
                        .replace("{used}", &used.to_string())
                        .replace("{limit}", &limit.to_string()),
                );
                response.clicked()
            });
        if clicked {
            ui.local_mut(
                "limit-draft",
                || None,
                |draft| *draft = Some((limit.to_string(), true)),
            );
            ui.request_repaint();
        }
    }

    fn card(
        &self,
        ui: &mut Ui<'_>,
        step: &WorkflowStep,
        at: Box,
        hits: &mut Vec<Hit>,
        gesture: Option<&mut Gesture>,
        extra: &mut impl FnMut(&mut Ui<'_>, &WorkflowStep, &WorkflowStepState),
    ) {
        let theme = ui.theme();
        let state = self
            .run
            .and_then(|run| super::step_state(run, at.index, step));
        let status = state.map(|s| s.status);
        let selected = self.selected == Some(step.id.as_str());
        let human = step.kind == WorkflowStepKind::Human;
        let tone = status
            .map(|s| status_color(&theme, s))
            .unwrap_or(theme.accent);
        let urgent = matches!(
            status,
            Some(
                WorkflowStepStatus::NeedsAttention
                    | WorkflowStepStatus::Running
                    | WorkflowStepStatus::AwaitingDecision
                    | WorkflowStepStatus::AwaitingInput
            )
        );
        let tint = if selected { theme.accent } else { tone };
        let edge = if selected || urgent {
            tint.alpha(0.85)
        } else {
            theme.foreground.alpha(0.12)
        };
        ui.column()
            .absolute()
            .left(at.x)
            .top(at.y)
            .w(at.w)
            .h(at.h)
            .children(|ui| {
                let response = ui.action_row(&step.title, None, |ui, _| {
                    ui.column()
                        .w(at.w)
                        .h(at.h)
                        .px(15)
                        .py(13)
                        .gap(9)
                        .rounded(20)
                        .bg(theme.surface)
                        .when(human, |s| {
                            s.bg_gradient(cpui::Gradient::linear(
                                180.,
                                if theme.is_dark() {
                                    Color::hex(0x473323)
                                } else {
                                    Color::hex(0xfff0df)
                                },
                                theme.surface,
                            ))
                        })
                        .border(1, edge)
                        .when(selected || urgent, |s| s.ring(3, tint.alpha(0.15)))
                        .shadow(
                            14,
                            5,
                            if selected {
                                theme.accent.alpha(0.12)
                            } else {
                                Color::hex(0).alpha(0.065)
                            },
                        )
                        .children(|ui| {
                            self.card_body(ui, step, state, self.editing && at.w < 280.)
                        });
                });
                if self.reveal && selected {
                    ui.scroll_into_view(&response);
                }
                if let Some(g) = gesture {
                    g.card(ui, &response, step, at, hits);
                } else if response.clicked() {
                    hits.push(Hit::Card(step.id.clone()));
                }
                if let Some(state) = state {
                    ui.column()
                        .absolute()
                        .left(15)
                        .bottom(12)
                        .w(at.w - 30.)
                        .children(|ui| extra(ui, step, state));
                }
            });
    }

    fn card_body(
        &self,
        ui: &mut Ui<'_>,
        step: &WorkflowStep,
        state: Option<&WorkflowStepState>,
        wrap: bool,
    ) {
        let theme = ui.theme();
        let human = step.kind == WorkflowStepKind::Human;
        let status = state.map(|s| s.status);
        ui.row()
            .h(19)
            .w_fill()
            .pr(if self.editing { 25. } else { 0. })
            .gap(5)
            .items_center()
            .children(|ui| {
                ui.text(&step.title)
                    .text_size(13.5)
                    .font_semibold()
                    .truncate()
                    .w_fill();
                if let Some(path) = state.and_then(|s| s.cwd.as_deref()) {
                    let icon =
                        assets::icon_color_at(ui, "git-branch", false, theme.muted_foreground, 14.);
                    let response = ui.image(&icon).size(14, 14).response();
                    ui.tooltip(&response, path);
                }
                if let Some(s) = status.filter(|s| *s != WorkflowStepStatus::Pending) {
                    let color = status_color(&theme, s);
                    ui.row()
                        .rounded_full()
                        .bg(color.alpha(0.11))
                        .h(19)
                        .px(7)
                        .gap(4)
                        .items_center()
                        .children(|ui| {
                            ui.canvas(5, 5)
                                .paint(|p| p.rounded(cpui::Rect::new(0., 0., 5., 5.), 2.5, color));
                            ui.text(assets::t(status_key(s)))
                                .text_size(10.5)
                                .font_medium()
                                .text_color(color);
                        });
                }
            });
        ui.row()
            .w_fill()
            .h(39)
            .px(7)
            .gap(8)
            .items_center()
            .rounded(11)
            .bg(well(&theme))
            .border(1, theme.foreground.alpha(0.06))
            .children(|ui| {
                let (model, effort) = option_labels(step);
                let agent = step.agent_id.as_deref().unwrap_or("bot");
                mark(ui, (!human).then_some(agent));
                let name = if human {
                    assets::t("workflow.humanStep").to_owned()
                } else if step.agent_id.is_none() {
                    assets::t("workflow.chooseModel").to_owned()
                } else {
                    display_model(model.unwrap_or(agent))
                };
                ui.text(name)
                    .font_semibold()
                    .text_size(12.5)
                    .truncate()
                    .w_fill();
                let level = if human {
                    Some(assets::t("common.confirm").to_owned())
                } else {
                    effort.map(first_upper)
                };
                if let Some(level) = level {
                    ui.row()
                        .h(21)
                        .px(7)
                        .items_center()
                        .rounded_full()
                        .bg(theme.surface)
                        .border(1, theme.foreground.alpha(0.06))
                        .children(|ui| {
                            ui.text(level).text_size(10.5).font_medium().muted();
                        });
                }
            });
        ui.column()
            .h(if wrap { 36. } else { 17. })
            .w_fill()
            .children(|ui| {
                let prompt = if self.editing && step.prompt.is_empty() {
                    assets::t(if human {
                        "workflow.question"
                    } else {
                        "workflow.task"
                    })
                } else {
                    &step.prompt
                };
                ui.text(prompt)
                    .text_size(12.)
                    .muted()
                    .w_fill()
                    .line_clamp(if wrap { 2 } else { 1 });
            });
        if matches!(
            status,
            None | Some(
                WorkflowStepStatus::Done
                    | WorkflowStepStatus::Pending
                    | WorkflowStepStatus::AwaitingFix
                    | WorkflowStepStatus::Stopped
            )
        ) {
            ui.separator();
            ui.row()
                .h(15)
                .items_center()
                .gap(6)
                .w_fill()
                .children(|ui| {
                    if let Some(live) = state.filter(|s| s.thread_id.is_some()) {
                        ui.text(
                            assets::t("workflow.round").replace("{n}", &live.rounds.to_string()),
                        )
                        .text_size(11.)
                        .muted();
                        if !step.send_back.is_empty() {
                            ui.text(format!("{}/{}", live.send_back_used, step.send_back_limit))
                                .text_size(11.)
                                .text_color(theme.danger);
                        }
                        ui.spacer();
                        ui.text(format_args!("{} ›", assets::t("drawer.child")))
                            .text_size(11.)
                            .text_color(theme.accent);
                    } else if step.send_back.is_empty() {
                        if step.next.is_empty() {
                            ui.text(assets::t("workflow.end")).text_size(11.).muted();
                        } else {
                            let parallel = step.next.len() > 1;
                            let icon = assets::icon_color_at(
                                ui,
                                if parallel { "git-branch" } else { "arrow-down" },
                                false,
                                theme.muted_foreground,
                                12.,
                            );
                            ui.image(&icon).size(12, 12);
                            if parallel {
                                ui.text(assets::t("workflow.parallel"))
                                    .text_size(11.)
                                    .muted();
                                ui.spacer();
                                ui.text(format_args!("× {}", step.next.len()))
                                    .text_size(11.)
                                    .muted();
                            } else if let Some(target) =
                                self.steps.iter().find(|s| s.id == step.next[0])
                            {
                                if !self.editing {
                                    ui.text(assets::t("workflow.next")).text_size(11.).muted();
                                    ui.spacer();
                                }
                                ui.text(&target.title)
                                    .text_size(11.)
                                    .muted()
                                    .truncate()
                                    .w_fill();
                            }
                        }
                    } else {
                        let used = state.map_or(0, |s| s.send_back_used);
                        ui.text(
                            assets::t("workflow.sentBackCount")
                                .replace("{used}", &used.to_string())
                                .replace("{limit}", &step.send_back_limit.to_string()),
                        )
                        .text_size(10.5)
                        .muted();
                        ui.spacer();
                        ui.text(
                            assets::t("workflow.sendsBackTo")
                                .replace("{n}", &step.send_back.len().to_string()),
                        )
                        .text_size(10.5)
                        .text_color(theme.danger)
                        .truncate();
                    }
                });
        }
    }
}

fn arrow(p: &mut cpui::Painter<'_>, tip: (f32, f32), dir: (f32, f32), color: Color) {
    let (dx, dy) = dir;
    let back = (tip.0 - dx * 6., tip.1 - dy * 6.);
    let side = (-dy * 4., dx * 4.);
    p.line((back.0 + side.0, back.1 + side.1), tip, 1.6, color);
    p.line((back.0 - side.0, back.1 - side.1), tip, 1.6, color);
}

/// Dots for small limits, a ring above five; the count is written beside it.
fn used_meter(ui: &mut Ui<'_>, used: u32, limit: u32, color: Color) {
    if limit > 5 {
        ui.canvas(12, 12).pointer_events_none().paint(|p| {
            p.circle((6., 6.), 4.5, 1.6, color.alpha(0.25));
            let share = used.min(limit) as f32 / limit as f32;
            let point = |a: f32| (6. + a.cos() * 4.5, 6. + a.sin() * 4.5);
            let mut start = point(-std::f32::consts::FRAC_PI_2);
            for step in 0..(share * 40.).ceil() as usize {
                let a =
                    (step + 1) as f32 / 40. * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                let end = point(a);
                p.line(start, end, 1.6, color);
                start = end;
            }
        });
        return;
    }
    let width = (limit.max(1) * 7) as f32;
    ui.canvas(width, 12.).pointer_events_none().paint(|p| {
        for i in 0..limit {
            let center = (3.5 + i as f32 * 7., 6.);
            if i < used {
                p.rounded(cpui::Rect::new(center.0 - 3., 3., 6., 6.), 3., color);
            } else {
                p.circle(center, 2.5, 1.1, color.alpha(0.6));
            }
        }
    });
}

/// The model and effort values a step chose, for its card.
pub(super) fn option_labels(step: &WorkflowStep) -> (Option<&str>, Option<&str>) {
    inference_labels(&step.options)
}
pub(super) fn inference_labels(
    options: &std::collections::BTreeMap<String, String>,
) -> (Option<&str>, Option<&str>) {
    let model = options
        .get("model")
        .or_else(|| {
            options
                .iter()
                .find(|(id, _)| id.to_ascii_lowercase().contains("model"))
                .map(|(_, v)| v)
        })
        .map(String::as_str);
    let effort = options
        .iter()
        .find(|(id, _)| {
            let id = id.to_ascii_lowercase();
            ["effort", "reason", "thought", "think"]
                .iter()
                .any(|w| id.contains(w))
        })
        .map(|(_, v)| v.as_str());
    (model, effort)
}

pub(super) fn status_key(status: WorkflowStepStatus) -> &'static str {
    match status {
        WorkflowStepStatus::Pending => "workflow.status.pending",
        WorkflowStepStatus::Queued => "workflow.status.queued",
        WorkflowStepStatus::Running => "workflow.status.running",
        WorkflowStepStatus::AwaitingInput => "workflow.status.awaiting_input",
        WorkflowStepStatus::AwaitingDecision => "workflow.status.awaiting_decision",
        WorkflowStepStatus::Rejected => "workflow.status.rejected",
        WorkflowStepStatus::AwaitingFix => "workflow.status.awaiting_fix",
        WorkflowStepStatus::NeedsAttention => "workflow.status.needs_attention",
        WorkflowStepStatus::Done => "workflow.status.done",
        WorkflowStepStatus::Stopped => "workflow.status.stopped",
    }
}

pub(super) fn status_color(theme: &cpui::Theme, status: WorkflowStepStatus) -> Color {
    match status {
        WorkflowStepStatus::Done => theme.success,
        WorkflowStepStatus::NeedsAttention | WorkflowStepStatus::Rejected => theme.danger,
        WorkflowStepStatus::AwaitingInput
        | WorkflowStepStatus::AwaitingDecision
        | WorkflowStepStatus::AwaitingFix => theme.warning,
        WorkflowStepStatus::Stopped | WorkflowStepStatus::Pending => theme.muted_foreground,
        WorkflowStepStatus::Running | WorkflowStepStatus::Queued => theme.accent,
    }
}
