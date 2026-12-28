//! What an agent can run on that a message calls with @. It looks like the page of that agent in the
//! menu that switches the model. Here the keyboard stays with the message, whose keys come as `row`.
use super::{
    PickerEntry, PickerLook, Ui, about_model, assets, effort_control, field_row, picker_head,
    picker_keys, picker_loading, picker_title,
};
use arco_proto::{ConfigChoice, ConfigOption};
use cpui::Response;

const ROW: f32 = 34.;
/// With a second line that says what a model is for.
const TALL_ROW: f32 = 44.;

/// How far Arco knows what an agent offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Known {
    All,
    Loading,
    /// The agent only says it in a session, and the user has not asked for one.
    Waits,
}

pub(crate) enum CallAction {
    /// To the other agents.
    Back,
    /// The user is done.
    Close,
    /// The ID of a model.
    Model(String),
    /// The value of an effort.
    Effort(String),
    /// Ask the agent, also after it failed to answer.
    Load,
}

pub(crate) struct CallPanel<'a> {
    pub(crate) agent: &'a str,
    pub(crate) name: &'a str,
    pub(crate) account: Option<&'a str>,
    pub(crate) width: f32,
    /// The room for the models.
    pub(crate) height: f32,
    /// How many models the agent has, and whether people have to look for one.
    pub(crate) count: usize,
    pub(crate) searchable: bool,
    /// Whether some of all its models have meters.
    pub(crate) meters: bool,
    /// The models that fit what was typed.
    pub(crate) models: &'a [ConfigChoice],
    /// The ID of the one in use.
    pub(crate) chosen: Option<&'a str>,
    /// The model that the keys are on. Without one they still belong to the message.
    pub(crate) row: Option<usize>,
    /// Scrolls to this model.
    pub(crate) reveal: Option<usize>,
    /// The efforts of the model in use.
    pub(crate) efforts: Option<&'a ConfigOption>,
    pub(crate) models_known: Known,
    pub(crate) efforts_known: Known,
    pub(crate) error: &'a str,
}

impl CallPanel<'_> {
    /// Returns what the pointer did, and the field to search in.
    pub(crate) fn show(
        &self,
        ui: &mut Ui<'_>,
        search: &mut String,
    ) -> (Option<CallAction>, Option<Response>) {
        let (mut action, mut field) = (None, None);
        // The panel's 5-pixel inset and a row's 8 on both sides.
        let mut look = PickerLook::new(ui, self.width - 26., self.meters && self.width >= 330.);
        look.compact = true;
        let mark = assets::icon_color_at(ui, self.agent, true, look.strong, 16.);
        ui.column().w_fill().p(5).gap(2).children(|ui| {
            if picker_title(ui, &look, self.width, (self.name, self.account)) {
                action = Some(CallAction::Back);
            }
            ui.separator();
            let mut caption = self
                .row
                .and_then(|row| self.models.get(row))
                .map(about_model);
            match self.models_known {
                Known::Loading => picker_loading(ui, &look, self.width, &mark),
                Known::Waits => load(ui, &mut action),
                Known::All if self.count > 0 => {
                    if self.searchable {
                        field = Some(search_field(ui, search));
                    }
                    picker_head(ui, &look, assets::t("composer.model"));
                    if let Some(lit) = self.list(ui, &look, &mark, &mut action) {
                        caption = Some(about_model(lit));
                    }
                    self.efforts(ui, &look, &mut action);
                }
                Known::All => {}
            }
            if !self.error.is_empty() {
                self.failure(ui, &mut action);
            }
            ui.separator();
            let caption = caption.filter(|caption| !caption.is_empty());
            let caption = caption.as_deref().unwrap_or(assets::t("composer.callHint"));
            let keys: &[&str] = match self.row {
                _ if self.models.is_empty() => &[],
                None => &["↓"],
                Some(_) if self.efforts.is_some() => &["↑↓", "←→", "↵"],
                Some(_) => &["↑↓", "↵"],
            };
            picker_keys(ui, &look, caption, self.width - 10., keys);
        });
        (action, field)
    }

    /// Returns the model below the pointer.
    fn list(
        &self,
        ui: &mut Ui<'_>,
        look: &PickerLook,
        mark: &cpui::Bitmap,
        action: &mut Option<CallAction>,
    ) -> Option<&ConfigChoice> {
        if self.models.is_empty() {
            ui.row()
                .w_fill()
                .h(ROW)
                .px(8)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("find.noResults")).text_sm().muted();
                });
            return None;
        }
        let tall = |model: &ConfigChoice| !about_model(model).is_empty();
        let height = if self.models.iter().any(tall) {
            TALL_ROW
        } else {
            ROW
        };
        let mut below = None;
        let list = ui
            .list(self.models.len())
            .row_height(height)
            .h((self.models.len() as f32 * height).min(self.height))
            .show(|ui, index| {
                let model = &self.models[index];
                let here = self.row == Some(index);
                let checked = self.chosen == Some(&model.value);
                let about = about_model(model);
                let entry = PickerEntry::Model(&about);
                let row = field_row(ui, look, mark, model, entry, (here, checked));
                if row.row.clicked() {
                    *action = Some(CallAction::Model(model.value.clone()));
                }
                if row.lit && !here {
                    below = Some(index);
                }
            });
        if let Some(row) = self.reveal {
            ui.scroll_to_row(&list, row);
        }
        below.map(|index| &self.models[index])
    }

    fn efforts(&self, ui: &mut Ui<'_>, look: &PickerLook, action: &mut Option<CallAction>) {
        match self.efforts_known {
            Known::All => {
                if let Some(option) = self.efforts {
                    ui.separator();
                    if let Some(value) = effort_control(ui, look, option, true) {
                        *action = Some(if value == option.current_value && self.chosen.is_some() {
                            CallAction::Close
                        } else {
                            CallAction::Effort(value)
                        });
                    }
                }
            }
            // As high as the efforts, so that the models above keep their place.
            Known::Loading => {
                ui.separator();
                let column = ui.column().w_fill().px(8).pt(8).pb(10).gap(8);
                column.children(|ui| {
                    ui.text(assets::t("composer.effort"))
                        .text_size(13.)
                        .text_color(look.secondary);
                    let track = ui.row().w_fill().h(28).rounded(8).bg(look.fill);
                    track.items_center().justify_center().children(|ui| {
                        crate::activity::loading(ui, 12.);
                    });
                });
            }
            Known::Waits => {
                ui.separator();
                load(ui, action);
            }
        }
    }

    fn failure(&self, ui: &mut Ui<'_>, action: &mut Option<CallAction>) {
        let row = ui.row().w_fill().items_center().p(8).gap(8);
        row.children(|ui| {
            ui.text(self.error).text_sm().muted().w_fill();
            if ui.button(assets::t("common.retry")).small().clicked() {
                *action = Some(CallAction::Load);
            }
        });
    }
}

fn load(ui: &mut Ui<'_>, action: &mut Option<CallAction>) {
    let row = ui.row().w_fill().items_center().p(8).gap(8);
    row.children(|ui| {
        ui.text(assets::t("composer.callLoadHint"))
            .text_sm()
            .muted()
            .w_fill();
        if ui.button(assets::t("composer.callLoad")).small().clicked() {
            *action = Some(CallAction::Load);
        }
    });
}

fn search_field(ui: &mut Ui<'_>, search: &mut String) -> Response {
    let mut field = None;
    ui.column().p(4).w_fill().children(|ui| {
        let input = ui
            .text_input(search)
            .placeholder(assets::t("composer.searchModels"));
        field = Some(input.w_fill().response());
    });
    field.unwrap()
}
