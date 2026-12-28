//! Show the chosen agent and model, leaving other agents in the @ menu.
use super::*;
use std::ops::Range;

/// A longer draft is most likely pasted, and this looks at it in every frame.
const LONGEST: usize = 64 * 1024;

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
            .map(|(range, index)| (range, callees[index].0.id.clone()));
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

    /// A completed address at the start of the draft is a button. Keep the original
    /// bytes in the draft for routing, including the precise account and effort.
    pub(crate) fn call_chip(
        &mut self,
        ui: &mut Ui<'_>,
        draft: &str,
        calls: &[(Range<usize>, String)],
    ) -> usize {
        let Some((range, agent)) = calls.first() else {
            return 0;
        };
        if range.start != 0 || !draft[range.end..].starts_with(' ') {
            return 0;
        }
        let full = &draft[range.clone()];
        let Some(label) = call_label(full) else {
            return 0;
        };
        let state = &self.product.completions;
        if state.trigger != state.dismissed
            && state
                .trigger
                .as_ref()
                .is_some_and(|t| t.start == 0 && t.call.is_some())
        {
            return 0;
        }
        let theme = ui.theme();
        let size = theme.text_size(13.);
        let width = ui
            .font_system()
            .measure(cpui::Font::ui(size), &label)
            .ceil()
            + 42.;
        let width = width.min(ui.available_width());
        let mark = assets::icon_color_at(ui, agent, true, theme.foreground, 16.);
        let mut clicked = false;
        ui.column().w(width).pb(5).children(|ui| {
            let button = ui.action_row(full, None, |ui, row| {
                let fill = if row.hovered() {
                    theme.accent.alpha(0.2)
                } else {
                    wash(&theme)
                };
                ui.row()
                    .w_fill()
                    .h(25. * theme.text_scale)
                    .px(8)
                    .gap(5)
                    .items_center()
                    .rounded(7)
                    .bg(fill)
                    .children(|ui| {
                        ui.image(&mark).size(16, 16);
                        ui.text(&label)
                            .text_size(13.)
                            .text_color(theme.foreground)
                            .truncate();
                    });
            });
            ui.tooltip(&button, full);
            clicked = button.clicked();
        });
        let end = range.end + 1;
        if let Some(input) = state.input {
            let at_start = self.composer_owns_keys(ui)
                && ui.input().preedit.is_empty()
                && ui
                    .text_selection(&input)
                    .is_some_and(|s| s.caret == 0 && s.anchor == 0);
            if clicked || (at_start && ui.take_key(Key::Backspace)) {
                self.product.completions.dismissed = None;
                ui.focus(&input);
                ui.select_text(&input, end..end);
                return 0;
            }
        }
        end
    }
}

pub(crate) fn call_label(full: &str) -> Option<String> {
    let (_, details) = full.strip_suffix(')')?.rsplit_once(" (")?;
    let model = details.split(',').next()?.trim();
    (!model.is_empty()).then(|| model_label(model))
}

fn model_label(model: &str) -> String {
    if let Some(rest) = model.strip_prefix("GPT-")
        && let Some((version, name)) = rest.split_once([' ', '-'])
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        && !name.is_empty()
    {
        return format!("{name} {version}");
    }
    model.to_owned()
}

#[test]
fn display_model_names_keep_the_version() {
    assert_eq!(model_label("GPT-6.1 Terra"), "Terra 6.1");
    assert_eq!(model_label("GPT-6.2-Sol"), "Sol 6.2");
    assert_eq!(model_label("Opus 5.6"), "Opus 5.6");
}
