use super::ModelCatalog;
use super::{
    Conversation, ModelChip, MoreModels, PickerEntry, PickerLook, Ui, about_model, assets,
    capitalized, chip_model, composer_style, effort_control, flyout_width, model_description,
    model_rating, more_models, name_parts, picker_foot, picker_head, picker_row, picker_width,
    switch_row, switch_row_link,
};
#[path = "model/menu.rs"]
mod menu;
pub(super) use menu::ModelMenu;

impl Conversation {
    /// What the model control shows: the agent's icon, then the model, then the effort.
    pub(super) fn model_chip_text(&mut self, selected: &str) -> Option<ModelChip> {
        let (new, agent) = self.selected_agent(selected);
        let switchable = !new && self.product.thread.as_ref().is_some_and(|t| t.resumable);
        if switchable && let Some(selection) = self.product.continuity.routes.get(selected) {
            let cwd = self.product.thread.as_ref().and_then(|t| t.cwd.as_deref());
            let menu = &mut self.product.continuity.switch_menu;
            return Some(ModelChip {
                agent: selection.target.agent_id.clone(),
                model: selection.target.label.clone(),
                effort: menu.effort(cwd.unwrap_or_default(), &selection.target),
                new: false,
                loading: false,
            });
        }
        let (model, thought) = composer_style::model_indices(&self.product.options);
        if let Some(index) = model {
            self.product
                .model_catalog
                .prepare(&self.product.options[index]);
        }
        // One that is not known yet has no name to show.
        let effort = thought
            .and_then(|index| composer_style::current(&self.product.options[index]))
            .map(|choice| choice.name.clone());
        let (name, can_load) = self.agent_label(&agent);
        // Without a model option the chip still carries the effort, under the agent's name, as
        // `option_controls` leaves the effort to it.
        let model = model
            .map(|index| {
                let option = &self.product.options[index];
                self.product
                    .model_catalog
                    .current
                    .map(|at| &option.choices[at].name)
                    .unwrap_or(&option.name)
                    .clone()
            })
            .or_else(|| {
                if switchable && thought.is_none() {
                    return Some(
                        if assets::language(&self.product.prefs).starts_with("zh") {
                            "切换模型"
                        } else {
                            "Switch model"
                        }
                        .into(),
                    );
                }
                (new || can_load || thought.is_some())
                    .then(|| name.unwrap_or_else(|| agent.clone()))
            })
            .filter(|model| !model.is_empty())?;
        let model = if self.product.model_catalog.keep_qualifier {
            model
        } else {
            chip_model(&model).to_owned()
        };
        let effort = effort
            .filter(|effort| !effort.is_empty() && *effort != model)
            .map(|effort| capitalized(&effort));
        self.model_summary(agent, model, effort, new, can_load)
    }

    fn agent_label(&self, agent: &str) -> (Option<String>, bool) {
        let name = self
            .product
            .agents
            .iter()
            .find(|info| info.id == agent)
            .map(|info| info.name.clone());
        let can_load = self.product.options.is_empty()
            && self
                .product
                .thread
                .as_ref()
                .is_some_and(|t| t.resumable || t.live);
        (name, can_load)
    }

    fn selected_agent(&self, selected: &str) -> (bool, String) {
        let new = selected.is_empty() || selected == self.product.new_draft_key;
        let agent = if new {
            self.product.agent.clone()
        } else {
            let thread = self.product.thread.as_ref();
            thread.map_or_else(|| self.product.agent.clone(), |t| t.agent_id.clone())
        };
        (new, agent)
    }

    fn model_summary(
        &self,
        agent: String,
        model: String,
        effort: Option<String>,
        new: bool,
        can_load: bool,
    ) -> Option<ModelChip> {
        Some(ModelChip {
            agent,
            model,
            effort,
            new,
            loading: if new {
                self.product.new_options.fetching()
            } else {
                can_load && self.pending_options().is_some()
            },
        })
    }
    /// The agent, model and reasoning effort in one control, such as "Opus high": its menu lists
    /// each model with what it is for, then the efforts.
    pub(super) fn model_chip(&mut self, ui: &mut Ui<'_>, chip: &ModelChip, width: f32) {
        let Some((trigger, foreground)) = self.model_trigger(ui, chip, width) else {
            return;
        };
        let enabled = !chip.new && self.product.thread.as_ref().is_some_and(|t| t.resumable);
        let direct = enabled && self.direct_switch();
        if trigger.clicked() {
            if !chip.new && !direct {
                self.refresh_menu_models();
            }
            self.product.continuity.switch_menu.page = direct.then(String::new);
            self.product.continuity.switch_menu.search.clear();
            if direct {
                self.open_switch_menu();
            }
            self.product.dialogs.fields.remove("composer-model");
            self.product.model_catalog.query = None;
            self.product.model_catalog.focus = None;
        }
        let mut changed = None;
        let width = picker_width(ui);
        // The panel's corners are rounder than a menu's; what is inside keeps the theme's.
        let inner = ui.theme();
        let mut panel = inner;
        panel.radius = 10.;
        ui.with_theme(panel, |ui| {
            ui.popover(&trigger)
                .side(cpui::Side::Top)
                .align(cpui::Align::End)
                .w(width)
                .compact()
                .children(|ui| {
                    ui.with_theme(inner, |ui| {
                        let parts = composer_style::chip(&self.product.options);
                        changed = self.model_choices(
                            ui,
                            ModelMenu {
                                chip,
                                parts: &parts,
                                width,
                                foreground,
                                direct,
                                enabled,
                            },
                        );
                    });
                });
        });
        if let Some((id, value)) = changed {
            self.change_option(&id, &value);
        }
    }

    fn direct_switch(&self) -> bool {
        self.product.continuity.routes.contains_key(&self.selected)
            || composer_style::model_indices(&self.product.options) == (None, None)
    }

    fn model_trigger(
        &self,
        ui: &mut Ui<'_>,
        chip: &ModelChip,
        width: f32,
    ) -> Option<(cpui::Response, cpui::Color)> {
        let palette = assets::current_palette();
        let hover = assets::color(&palette["accent"]);
        let muted = ui.theme().muted_foreground;
        let switching = self
            .product
            .continuity
            .routes
            .contains_key(self.draft_owner());
        let accent = assets::color(&palette["primary"]);
        let foreground = if switching {
            accent
        } else {
            ui.theme().foreground.alpha(0.8)
        };
        let icon_id = if chip.agent == "magpie" && chip.model.starts_with("claude/") {
            "claude"
        } else {
            &chip.agent
        };
        let icon = assets::icon_color_at(ui, icon_id, true, muted, 14.);
        let chevron = assets::icon_color_at(ui, "chevron-down", false, muted.alpha(0.7), 12.);
        let label = chip.label();
        let mut trigger = None;
        let width = if chip.loading {
            // Keep the trigger's identity when the spinner disappears with the reply.
            ui.key("model-spinner", |ui| {
                ui.row().h(28).items_center().children(|ui| {
                    crate::activity::loading_as(ui, 14., "");
                });
            });
            width - 20.
        } else {
            width
        };
        let (model_width, effort, effort_width, shortened) = Self::chip_layout(ui, chip, width);
        ui.row().w(width).children(|ui| {
            trigger = Some(ui.action_row(&label, None, |ui, response| {
                let background =
                    Self::chip_background(switching, response.hovered(), accent, hover);
                ui.row()
                    .w_fill()
                    .h(28)
                    .px(6)
                    .gap(6)
                    .items_center()
                    .rounded(6)
                    .bg(background)
                    .children(|ui| {
                        Self::chip_content(
                            ui,
                            chip,
                            &icon,
                            &chevron,
                            foreground,
                            model_width,
                            effort.map(|text| (text, effort_width)),
                        );
                    });
            }));
        });
        let trigger = trigger?;
        self.chip_tooltip(ui, &trigger, shortened, &label);
        Some((trigger, foreground))
    }
    fn chip_background(
        switching: bool,
        hovered: bool,
        accent: cpui::Color,
        hover: cpui::Color,
    ) -> cpui::Color {
        if switching {
            accent.alpha(if hovered { 0.14 } else { 0.075 })
        } else if hovered {
            hover
        } else {
            hover.alpha(0.)
        }
    }
    fn chip_layout<'a>(
        ui: &mut Ui<'_>,
        chip: &'a ModelChip,
        width: f32,
    ) -> (f32, Option<&'a str>, f32, bool) {
        // The model takes what the icon, the effort, the chevron, their gaps and padding leave.
        let (model_width, effort_width) = chip.text_widths(ui);
        let effort = chip
            .effort
            .as_deref()
            .filter(|_| width >= 50. + model_width.min(52.) + 6. + effort_width);
        let effort_room = if effort.is_some() {
            effort_width + 6.
        } else {
            0.
        };
        let text_room = (width - 50. - effort_room).max(0.);
        let shortened = model_width > text_room || effort != chip.effort.as_deref();
        let model_width = model_width.min(text_room);
        (model_width, effort, effort_width, shortened)
    }
    fn chip_content(
        ui: &mut Ui<'_>,
        chip: &ModelChip,
        icon: &cpui::Bitmap,
        chevron: &cpui::Bitmap,
        foreground: cpui::Color,
        model_width: f32,
        effort: Option<(&str, f32)>,
    ) {
        let muted = ui.theme().muted_foreground;
        ui.image(icon).size(14, 14);
        ui.text(&chip.model)
            .text_size(13.)
            .font_medium()
            .text_color(foreground)
            .w(model_width)
            .truncate();
        if let Some((effort, effort_width)) = effort {
            ui.text(effort)
                .text_size(13.)
                .text_color(muted)
                .w(effort_width);
        }
        ui.image(chevron).size(12, 12);
    }
    fn chip_tooltip(
        &self,
        ui: &mut Ui<'_>,
        trigger: &cpui::Response,
        shortened: bool,
        label: &str,
    ) {
        if let Some(route) = self.product.continuity.routes.get(self.draft_owner()) {
            let target = &route.target;
            ui.tooltip(
                trigger,
                format!(
                    "{} · {} · {} · {} · {}",
                    target.label,
                    target.model,
                    target.option_id,
                    target.agent_id,
                    target.account.as_deref().unwrap_or("—")
                ),
            );
        } else if shortened {
            ui.tooltip(trigger, label);
        }
    }

    fn model_choices(&mut self, ui: &mut Ui<'_>, menu: ModelMenu<'_>) -> Option<(String, String)> {
        let ModelMenu {
            chip,
            parts,
            foreground,
            direct,
            enabled,
            ..
        } = menu;
        if enabled && self.product.continuity.switch_menu.page.is_some() {
            self.switch_menu_ui(ui, direct, menu.width);
            return None;
        }
        let options = &self.product.options;
        let catalog = &mut self.product.model_catalog;
        let models = parts.model.map(|index| &options[index]);
        let look = menu.appearance(ui, catalog, models);
        let mut search = self
            .product
            .dialogs
            .fields
            .remove("composer-model")
            .unwrap_or_default();
        let mut changed = None;
        let mut lit = None;
        if let Some(option) = models {
            let mark = assets::icon_color_at(ui, &chip.agent, true, foreground, 16.);
            let picked = menu.pick(ui, &look, &mark, option, catalog, &mut search);
            lit = picked.lit;
            if let Some(at) = picked.chosen {
                let value = option.choices[at].value.clone();
                changed = Some((option.id.clone(), value));
                ui.close_popover();
                self.product.composer.request_focus = true;
            }
        }
        ui.column().w_fill().px(4).children(|ui| {
            if let Some(setting) = ModelMenu::settings(parts, ui, &look, options) {
                changed = Some(setting);
            }
        });
        let caption = ModelMenu::caption(models, lit.or(catalog.current));
        // Loading reasoning settings reads the selected model from product.options.
        self.model_recovery(ui, chip);
        if let Some(caption) = caption {
            ui.separator();
            picker_foot(ui, &look, &caption, menu.width);
        }
        if enabled {
            self.switch_link(ui);
        }
        if !search.is_empty() {
            self.product
                .dialogs
                .fields
                .insert("composer-model".into(), search);
        }
        changed
    }
    fn switch_link(&mut self, ui: &mut Ui<'_>) {
        ui.separator();
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        ui.column().w_fill().p(4).children(|ui| {
            if switch_row_link(
                ui,
                if zh {
                    "切换智能体"
                } else {
                    "Switch agent"
                },
                "",
                "refresh-cw",
                false,
            ) {
                self.open_switch_menu();
            }
        });
    }
    fn model_recovery(&mut self, ui: &mut Ui<'_>, chip: &ModelChip) {
        if chip.new && chip.agent == "magpie" && chip.loading {
            if self.product.options.is_empty() {
                ui.column().p(8).children(|ui| {
                    ui.text(assets::t("common.loading")).text_sm().muted();
                });
            }
            return;
        }
        if !chip.new
            && self.product.options.is_empty()
            && ui
                .menu_item(assets::t("composer.loadOptions"))
                .disabled(chip.loading)
                .clicked()
        {
            self.load_options(true);
        }
        if chip.new {
            ui.separator();
            ui.column().w_fill().p(4).children(|ui| {
                let label = if self.product.new_options.load_model_settings {
                    if assets::current_language().starts_with("zh") {
                        "加载此模型的推理设置"
                    } else {
                        "Load reasoning settings"
                    }
                } else {
                    assets::t("composer.loadOptions")
                };
                if ui.menu_item(label).clicked() {
                    self.load_options(true);
                }
                let option_error = self.product.new_options.failure().map(str::to_owned);
                if (self.product.new_options.unavailable() || option_error.is_some())
                    && ui
                        .menu_item(assets::t("composer.useDefaultModel"))
                        .disabled(!self.new_agent_can_send())
                        .clicked()
                {
                    self.use_default_model();
                    if option_error.as_ref() == Some(&self.status)
                        || self.status
                            == assets::text(&self.product.prefs, "composer.modelUnavailable")
                    {
                        self.status.clear();
                    }
                }
            });
        }
    }
}
