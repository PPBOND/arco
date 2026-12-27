//! Pointer coordinates are local to the scrolled canvas. Only a release commits a move.
use super::{Box, Color, Hit, Layout, Path, StrokeStyle, Ui, WorkflowStep, arrow, assets};

pub(in crate::workflows) enum Edit {
    Move(String, f32, f32),
    Link(String, String, bool),
    Pick(String, Option<bool>),
    Beside(String, bool),
    After(String),
    Delete(String),
    Model(String),
    Prompt(String),
}

#[derive(Default)]
pub(in crate::workflows) struct Gesture {
    pub(super) origin: (f32, f32),
    pub(in crate::workflows) actions: bool,
    drag: Option<Drag>,
    pub(in crate::workflows) pick: Option<(String, bool)>,
    point: Option<(f32, f32)>,
    suppress: bool,
}

struct Drag {
    id: String,
    back: Option<bool>,
    start: (f32, f32),
    offset: (f32, f32),
    moved: bool,
}

impl Gesture {
    pub(super) fn update(&mut self, ui: &mut Ui<'_>, layout: &mut Layout<'_>, hits: &mut Vec<Hit>) {
        self.suppress = false;
        if (self.actions || self.pick.is_some() || self.drag.is_some())
            && ui.take_key(cpui::Key::Escape)
        {
            self.actions = false;
            self.pick = None;
            self.drag = None;
            return;
        }
        let (ox, oy) = self.origin;
        self.point = ui.pointer().map(|(x, y)| (x - ox, y - oy));
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        let Some((x, y)) = self.point else { return };
        drag.moved |= (x - drag.start.0).hypot(y - drag.start.1) >= 4.;
        if drag.moved {
            self.suppress = true;
            if let Some(back) = drag.back {
                if ui.input().released {
                    if let Some(target) = layout.target(x, y) {
                        hits.push(Hit::Edit(Edit::Link(drag.id, target.to_owned(), back)));
                    }
                    return;
                }
            } else if let Some(b) = layout.boxes.get_mut(drag.id.as_str()) {
                b.x = (x - drag.offset.0).clamp(40., 12000.);
                b.y = (y - drag.offset.1).clamp(super::TOP, 16000.);
                if ui.input().released {
                    hits.push(Hit::Edit(Edit::Move(drag.id, b.x, b.y)));
                    return;
                }
            }
        }
        if ui.input().down {
            self.drag = Some(drag);
        }
    }

    fn press(
        &mut self,
        ui: &mut Ui<'_>,
        r: &cpui::Response,
        id: &str,
        at: Box,
        back: Option<bool>,
    ) {
        ui.grab(r);
        if r.pressed()
            && ui.input().pressed
            && let Some((x, y)) = self.point
        {
            self.drag = Some(Drag {
                id: id.into(),
                back,
                start: (x, y),
                offset: (x - at.x, y - at.y),
                moved: false,
            });
        }
    }

    pub(super) fn card(
        &mut self,
        ui: &mut Ui<'_>,
        r: &cpui::Response,
        step: &WorkflowStep,
        at: Box,
        hits: &mut Vec<Hit>,
    ) {
        if self.pick.is_none() {
            self.press(ui, r, &step.id, at, None);
        }
        if !r.clicked() || self.suppress {
            return;
        }
        let id = step.id.clone();
        if let Some((from, back)) = self.pick.take() {
            hits.push(Hit::Edit(Edit::Link(from, id, back)));
        } else if let Some((_, y)) = self
            .point
            .filter(|&(x, y)| contains(at, x, y) && ui.input().released)
        {
            let dy = y - at.y;
            if (40. ..78.).contains(&dy) {
                hits.push(Hit::Edit(Edit::Model(id)));
            } else if (90. ..at.h - 32.).contains(&dy) {
                hits.push(Hit::Edit(Edit::Prompt(id)));
            } else {
                hits.push(Hit::Card(id));
            }
        } else {
            hits.push(Hit::Card(id));
        }
    }

    pub(super) fn ports(
        &mut self,
        ui: &mut Ui<'_>,
        step: &WorkflowStep,
        b: Box,
        selected: bool,
        hits: &mut Vec<Hit>,
    ) {
        let id = &step.id;
        let show = selected && self.actions && self.pick.is_none() && !self.suppress;
        if show {
            insert_bar(ui, b, step, hits);
        }
        for back in [false, true] {
            let kind = if back { Control::Back } else { Control::Next };
            let active = self
                .pick
                .as_ref()
                .is_some_and(|(s, k)| s == id && *k == back);
            let r = control(ui, b, kind, active, &step.title);
            self.press(ui, &r, id, b, Some(back));
            if r.clicked() && !self.suppress {
                hits.push(Hit::Edit(Edit::Pick(id.clone(), (!active).then_some(back))));
            }
        }
        if control(ui, b, Control::Remove, false, &step.title).clicked() && !self.suppress {
            hits.push(Hit::Edit(Edit::Delete(id.clone())));
        }
        if show {
            for left in [true, false] {
                if control(ui, b, Control::Add(left), false, &step.title).clicked()
                    && !self.suppress
                {
                    hits.push(Hit::Edit(Edit::Beside(id.clone(), left)));
                }
            }
        }
    }

    pub(super) fn paint(
        &self,
        p: &mut cpui::Painter<'_>,
        layout: &Layout<'_>,
        accent: Color,
        danger: Color,
    ) {
        let Some(drag) = self.drag.as_ref().filter(|d| d.moved) else {
            return;
        };
        let (Some(back), Some((x, y)), Some(b)) =
            (drag.back, self.point, layout.boxes.get(drag.id.as_str()))
        else {
            return;
        };
        let mut path = Path::new();
        let color = if back { danger } else { accent };
        if back {
            let bend = (b.x + b.w).max(x) + 48.;
            let sy = b.cy() + 12.;
            path.move_to(b.x + b.w, sy)
                .cubic_to(bend, sy, bend, y, x, y);
        } else {
            let mid = (b.y + b.h + y) * 0.5;
            path.move_to(b.cx(), b.y + b.h)
                .cubic_to(b.cx(), mid, x, mid, x, y);
        }
        p.stroke_path(&path, StrokeStyle::new(2.).dash(&[5., 4.], 0.), color);
        arrow(p, (x, y), if back { (-1., 0.) } else { (0., 1.) }, color);
    }
}

fn insert_bar(ui: &mut Ui<'_>, b: Box, step: &WorkflowStep, hits: &mut Vec<Hit>) {
    let theme = ui.theme();
    let width = (b.w - 18.).min(212.);
    let y = b.y + b.h;
    ui.row()
        .absolute()
        .left(b.cx() - width / 2.)
        .top(y - 17.)
        .w(width)
        .h(34)
        .rounded_full()
        .bg(theme.surface)
        .border(1, theme.foreground.alpha(0.1))
        .shadow(10, 3, Color::hex(0).alpha(0.12))
        .p(3)
        .gap(30)
        .items_center()
        .children(|ui| {
            for (key, icon, parallel) in [
                ("workflow.beside", "git-branch", true),
                ("workflow.next", "plus", false),
            ] {
                let label = assets::t(key);
                let r = ui.column().w_fill().children(|ui| {
                    ui.action_row(format!("{label} · {}", step.title), None, |ui, r| {
                        let hot = r.hovered() || r.focused();
                        let glyph = assets::icon_color_at(ui, icon, false, theme.accent, 14.);
                        ui.row()
                            .w_fill()
                            .h(28)
                            .rounded_full()
                            .justify_center()
                            .items_center()
                            .gap(5)
                            .when(hot, |s| s.bg(theme.accent.alpha(0.10)))
                            .children(|ui| {
                                ui.image(&glyph).size(14, 14);
                                ui.text(label)
                                    .text_size(12.)
                                    .font_medium()
                                    .text_color(if hot { theme.accent } else { theme.foreground })
                                    .truncate();
                            });
                    })
                });
                if r.clicked() {
                    hits.push(Hit::Edit(if parallel {
                        Edit::Beside(step.id.clone(), false)
                    } else {
                        Edit::After(step.id.clone())
                    }));
                }
            }
        });
}

#[derive(Clone, Copy)]
enum Control {
    Next,
    Back,
    Add(bool),
    Remove,
}

fn control(ui: &mut Ui<'_>, b: Box, kind: Control, active: bool, title: &str) -> cpui::Response {
    let theme = ui.theme();
    let (cx, cy, key, ink) = match kind {
        Control::Next => (b.cx(), b.y + b.h, "workflow.pickNext", theme.accent),
        Control::Back => (
            b.x + b.w + 19.,
            b.cy() + 12.,
            "workflow.pickBack",
            theme.danger,
        ),
        Control::Add(left) => (
            if left { b.x - 19. } else { b.x + b.w + 19. },
            b.y + 35.,
            "workflow.addBeside",
            theme.accent,
        ),
        Control::Remove => (
            b.x + b.w - 24.,
            b.y + 22.,
            "workflow.deleteStep",
            theme.muted_foreground,
        ),
    };
    let label = assets::t(key);
    let spoken = if matches!(kind, Control::Next | Control::Back) {
        format!("{label} · {title}")
    } else {
        label.to_owned()
    };
    let r = ui
        .column()
        .absolute()
        .left(cx - 12.)
        .top(cy - 12.)
        .w(24)
        .h(24)
        .children(|ui| {
            ui.action_row(spoken, None, |ui, r| {
                let lit = active || r.hovered() || r.focused();
                ui.canvas(24, 24).pointer_events_none().paint(|p| {
                    let (w, h) = p.size();
                    let center = (w / 2., h / 2.);
                    if matches!(kind, Control::Remove) && !lit {
                        p.rounded(cpui::Rect::new(0., 0., w, h), w / 2., ink.alpha(0.09));
                    } else {
                        p.rounded(
                            cpui::Rect::new(0., 0., w, h),
                            w / 2.,
                            if lit { ink } else { theme.surface },
                        );
                        p.circle(center, w / 2. - 0.5, 1., ink.alpha(0.36));
                    }
                    glyph(p, kind, if lit { theme.accent_foreground } else { ink });
                });
            })
        });
    ui.tooltip(&r, label);
    r
}

// The ring and glyph share the same local centre at any DPI, without button padding or font baselines.
fn glyph(p: &mut cpui::Painter<'_>, kind: Control, color: Color) {
    let (w, h) = p.size();
    let (x, y) = (w / 2., h / 2.);
    let r = w * 0.22;
    let mut path = Path::new();
    match kind {
        Control::Add(_) => {
            path.move_to(x - r, y)
                .line_to(x + r, y)
                .move_to(x, y - r)
                .line_to(x, y + r);
        }
        Control::Next => {
            path.move_to(x, y - r)
                .line_to(x, y + r)
                .move_to(x - r * 0.8, y + r * 0.2)
                .line_to(x, y + r)
                .line_to(x + r * 0.8, y + r * 0.2);
        }
        Control::Back => {
            path.move_to(x - r * 0.35, y - r)
                .line_to(x - r, y - r * 0.35)
                .line_to(x - r * 0.35, y + r * 0.3);
            path.move_to(x - r, y - r * 0.35)
                .line_to(x + r * 0.32, y - r * 0.35)
                .cubic_to(
                    x + r * 1.22,
                    y - r * 0.35,
                    x + r * 1.22,
                    y + r,
                    x + r * 0.32,
                    y + r,
                )
                .line_to(x - r * 0.5, y + r);
        }
        Control::Remove => {
            let r = r * 0.75;
            path.move_to(x - r, y - r)
                .line_to(x + r, y + r)
                .move_to(x - r, y + r)
                .line_to(x + r, y - r);
        }
    }
    p.stroke_path(
        &path,
        StrokeStyle::new(if w < 20. { 1.2 } else { 1.5 }).cap(cpui::LineCap::Round),
        color,
    );
}

pub(super) fn badge_icon(ui: &mut Ui<'_>, color: Color) {
    ui.canvas(16, 16).pointer_events_none().paint(|p| {
        p.rounded(cpui::Rect::new(0., 0., 16., 16.), 8., color.alpha(0.09));
        glyph(p, Control::Back, color);
    });
}

impl Layout<'_> {
    pub(super) fn target(&self, x: f32, y: f32) -> Option<&str> {
        // Overlapping cards are painted in template order.
        self.boxes
            .iter()
            .filter(|(_, b)| contains(**b, x, y))
            .max_by_key(|(_, b)| b.index)
            .map(|(&id, _)| id)
    }
}

fn contains(b: Box, x: f32, y: f32) -> bool {
    x >= b.x && x <= b.x + b.w && y >= b.y - 6. && y <= b.y + b.h
}

#[test]
fn a_link_lands_on_the_last_painted_overlapping_card() {
    let mut steps = ["back", "front"].map(|id| {
        serde_json::from_value::<WorkflowStep>(serde_json::json!({
            "id":id, "title":id, "kind":"human", "prompt":"", "x":100, "y":100
        }))
        .unwrap()
    });
    for expected in ["front", "back"] {
        let layout = super::layout(&steps, None, 800.);
        assert_eq!(layout.target(120., 120.), Some(expected));
        assert_eq!(layout.target(10., 10.), None);
        steps.reverse();
    }
}
