//! The agents that a message can call, as tags below its text. A click calls one. Behind an agent
//! that the message calls already it opens the panel with its models and efforts.
use super::*;
use std::ops::Range;

/// A longer draft is most likely pasted, and this looks at it in every frame.
const LONGEST: usize = 64 * 1024;
const HEIGHT: f32 = 22.;
const GAP: f32 = 5.;

/// The wash behind a name that calls an agent, in a draft as in a message.
pub(crate) fn wash(theme: &cpui::Theme) -> cpui::Color {
    let share = if theme.is_dark() { 0.24 } else { 0.12 };
    theme.accent.alpha(share)
}

/// A name on that wash.
pub(crate) fn ink(theme: &cpui::Theme) -> cpui::Color {
    let share = if theme.is_dark() { 0.35 } else { 0.12 };
    theme.accent.mix(theme.foreground, share)
}

/// What the user did with the tags.
enum Asked {
    /// Writes this into the message.
    Write(String),
    /// Goes behind the call that ends here.
    Show(usize),
}

impl Conversation {
    /// The calls in a draft, each with what calls the agent.
    pub(crate) fn draft_calls(&self, draft: &str) -> Vec<(Range<usize>, String)> {
        if draft.len() > LONGEST || !draft.contains('@') || !self.can_call_agents() {
            return Vec::new();
        }
        let callees = self.callees();
        let calls = calls_in(draft, callees.iter().map(|(_, name)| *name));
        let named = calls
            .into_iter()
            .map(|(range, index)| (range, callees[index].1.to_owned()));
        named.collect()
    }

    /// Whether a draft calls an agent where the user switched child sessions off.
    pub(crate) fn calls_in_vain(&self, draft: &str) -> bool {
        if draft.len() > LONGEST || !draft.contains('@') || self.calls() != Calls::Off {
            return false;
        }
        let callees = self.callees();
        !calls_in(draft, callees.iter().map(|(_, name)| *name)).is_empty()
    }

    /// Says that nobody would take the task, and offers to change that.
    pub(crate) fn calls_off(&mut self, ui: &mut Ui<'_>, input: &Response) {
        if super::suggestions::popup::calls_off(ui) {
            self.change_option(arco_proto::CHILD_SESSIONS_OPTION, "enabled");
            ui.focus(input);
        }
    }

    /// Returns whether there are tags to show.
    pub(crate) fn has_call_tags(&self) -> bool {
        if !self.can_call_agents() || self.low_pane() {
            return false;
        }
        let own = self.completion_owner();
        self.callable_agents().any(|agent| agent.id != own.agent)
    }

    pub(crate) fn call_tags(
        &mut self,
        ui: &mut Ui<'_>,
        input: &Response,
        draft: &str,
        calls: &[(Range<usize>, String)],
    ) {
        let owner = self.completion_owner();
        let tags = self.agent_choices(&owner.agent, "");
        let called = |tag: &Choice| {
            let name = &tag.insert.trim_end()[1..];
            let mut calls = calls.iter();
            calls
                .find(|(_, called)| called == name)
                .map(|(at, _)| at.end)
        };
        let room = ui.available_width();
        let size = ui.theme().text_size(12.);
        let fonts = ui.font_system();
        // A pixel for the edge and 7 inside it, on both sides.
        let width = |text: &str| (fonts.measure(cpui::Font::ui(size), text) + 1.).ceil() + 16.;
        let widths: Vec<f32> = tags
            .iter()
            .map(|tag| width(tag.insert.trim_end()))
            .collect();
        let more = width("+99");
        let mut shown = 0;
        let mut used = 0.;
        for (index, width) in widths.iter().enumerate() {
            let rest = if index + 1 == tags.len() {
                0.
            } else {
                more + GAP
            };
            if used + width + rest > room {
                break;
            }
            (shown, used) = (index + 1, used + width + GAP);
        }
        let hint = assets::t("composer.agentsHint");
        let mut asked = None;
        let height = HEIGHT * ui.theme().text_scale;
        let row = ui.row().w_fill().h(height);
        let row = row.gap(GAP).items_center();
        row.children(|ui| {
            for (tag, width) in tags.iter().zip(&widths).take(shown) {
                let name = tag.insert.trim_end();
                let end = called(tag);
                let row = ui.key(name, |ui| draw(ui, name, name, *width, end.is_some()));
                if row.clicked() {
                    asked = Some(end.map_or_else(|| Asked::Write(tag.insert.clone()), Asked::Show));
                }
                match (end, tag.detail.as_str()) {
                    (Some(_), _) => ui.tooltip(&row, assets::t("composer.callOptions")),
                    (None, "") => ui.tooltip(&row, hint),
                    (None, account) => ui.tooltip(&row, format!("{account} · {hint}")),
                };
            }
            if shown < tags.len() {
                let label = format!("+{}", tags.len() - shown);
                let lit = tags[shown..].iter().any(|tag| called(tag).is_some());
                let name = assets::t("composer.mention");
                let row = draw(ui, &label, name, more, lit);
                ui.tooltip(&row, name);
                if row.clicked() {
                    asked = Some(Asked::Write("@".to_owned()));
                }
            }
        });
        let Some(asked) = asked else {
            return;
        };
        match asked {
            Asked::Show(end) if draft[end..].starts_with(' ') => {
                ui.select_text(input, end + 1..end + 1);
            }
            Asked::Show(end) => ui.replace_text(input, end..end, " "),
            Asked::Write(text) => {
                // The previous frame's trigger may point into a different draft.
                let range = ui.text_selection(input).map(|selection| selection.range());
                let range = range.filter(|range| draft.get(range.clone()).is_some());
                let range = range.unwrap_or(draft.len()..draft.len());
                let range = if range.is_empty()
                    && let Some(begun) = trigger(draft, range.end)
                    && !begun.command
                {
                    begun.start..begun.end
                } else {
                    range
                };
                let apart = if starts_name(&draft[..range.start]) {
                    ""
                } else {
                    " "
                };
                ui.replace_text(input, range, &[apart, &text].concat());
            }
        }
        self.product.completions.dismissed = None;
        self.product.completions.pasted = false;
        self.mark_draft(&owner.thread);
        ui.focus(input);
    }
}

fn draw(ui: &mut Ui<'_>, text: &str, label: &str, width: f32, lit: bool) -> Response {
    let theme = ui.theme();
    let mut response = None;
    ui.column().w(width).children(|ui| {
        let mut round = theme;
        round.radius = 6.;
        response = Some(ui.with_theme(round, |ui| {
            ui.action_row(label, Some(lit), |ui, row| {
                let hot = row.hovered() || row.focused();
                let (edge, fill, color) = if lit {
                    let fill = wash(&theme);
                    (theme.accent.alpha(0.42), fill, ink(&theme))
                } else if hot {
                    let fill = theme.foreground.alpha(0.06);
                    (theme.border_strong, fill, theme.foreground)
                } else {
                    let fill = theme.foreground.alpha(0.025);
                    (theme.border, fill, theme.muted_foreground)
                };
                let tag = ui.row().w_fill().h(HEIGHT * theme.text_scale);
                let tag = tag.items_center().justify_center();
                tag.rounded(6).border(1, edge).bg(fill).children(|ui| {
                    ui.text(text).text_size(12.).text_color(color).truncate();
                });
            })
        }));
    });
    response.unwrap()
}
