use super::*;

pub(in crate::chat) struct ModelMenu<'a> {
    pub(super) chip: &'a ModelChip,
    pub(super) parts: &'a composer_style::Chip,
    pub(super) width: f32,
    pub(super) foreground: cpui::Color,
    pub(super) direct: bool,
    pub(super) enabled: bool,
}
#[derive(Default)]
pub(super) struct Selection {
    pub(super) chosen: Option<usize>,
    pub(super) lit: Option<usize>,
}

impl ModelMenu<'_> {
    pub(super) fn appearance(
        &self,
        ui: &mut Ui<'_>,
        catalog: &ModelCatalog,
        models: Option<&arco_proto::ConfigOption>,
    ) -> PickerLook {
        let width = self.width;
        let palette = assets::current_palette();
        let hover = assets::color(&palette["accent"]);
        let muted = ui.theme().muted_foreground;
        // The meters show when one listed model has a known family, and fit beside the names when
        // the picker is at least 300 wide.
        let meters = width >= 300.
            && models.is_some_and(|option| {
                catalog.main.iter().any(|&at| {
                    let choice = &option.choices[at];
                    model_rating(&choice.value, &choice.name).is_some()
                })
            });
        let line = ui.theme().foreground;
        let dark = ui.theme().is_dark();
        PickerLook {
            fill: hover,
            strong: line,
            secondary: muted,
            muted: muted.alpha(0.8),
            accent: assets::color(&palette["primary"]),
            bar: line.alpha(if dark { 0.32 } else { 0.28 }),
            bar_off: line.alpha(if dark { 0.1 } else { 0.08 }),
            row: width - 2. * (4. + 8.),
            meters,
            compact: false,
        }
    }
    pub(super) fn pick(
        &self,
        ui: &mut Ui<'_>,
        look: &PickerLook,
        mark: &cpui::Bitmap,
        option: &arco_proto::ConfigOption,
        catalog: &mut ModelCatalog,
        search: &mut String,
    ) -> Selection {
        let flyout = flyout_width(ui);
        let mut picked = None;
        let mut lit = None;
        let current = catalog.current;
        ui.column().w_fill().p(4).children(|ui| {
            picker_head(ui, look, assets::t("composer.model"));
            ui.scroll().w_fill().max_h(360).gap(0).children(|ui| {
                for &at in &catalog.main {
                    let choice = &option.choices[at];
                    let row = Self::model_row(ui, look, mark, choice, Some(at) == current);
                    if row.chosen {
                        picked = Some(at);
                    }
                    if row.lit {
                        lit = Some(at);
                    }
                }
            });
            if catalog.more.is_empty() {
                return;
            }
            let mut row = ui.theme();
            row.font_size = ui.theme().text_size(13.);
            ui.with_theme(row, |ui| {
                ui.submenu(assets::t("composer.moreModels"))
                    .detail(catalog.more.len())
                    .children(|ui| {
                        let list = MoreModels {
                            mark,
                            option,
                            width: flyout,
                        };
                        if let Some(at) = more_models(ui, look, &list, catalog, search) {
                            picked = Some(at);
                        }
                    });
            });
        });
        Selection {
            chosen: picked,
            lit,
        }
    }
    fn model_row(
        ui: &mut Ui<'_>,
        look: &PickerLook,
        mark: &cpui::Bitmap,
        choice: &arco_proto::ConfigChoice,
        checked: bool,
    ) -> super::super::picker::RowState {
        let (_, suffix) = name_parts(&choice.name);
        let description = model_description(
            suffix,
            choice
                .description
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    (!choice.name.eq_ignore_ascii_case(&choice.value))
                        .then_some(choice.value.as_str())
                }),
        );
        // The provider first, so that models of the same name
        // from two providers can be told apart.
        let description = model_description(
            choice.group.as_deref().unwrap_or_default(),
            Some(&description),
        );
        picker_row(
            ui,
            look,
            mark,
            choice,
            PickerEntry::Model(&description),
            checked,
        )
    }
    pub(in crate::chat) fn settings(
        parts: &composer_style::Chip,
        ui: &mut Ui<'_>,
        look: &PickerLook,
        options: &[arco_proto::ConfigOption],
    ) -> Option<(String, String)> {
        let mut changed = None;
        if let Some(index) = parts.effort {
            if parts.model.is_some() {
                ui.separator();
            }
            let option = &options[index];
            if let Some(value) = effort_control(ui, look, option) {
                changed = Some((option.id.clone(), value));
            }
        }
        // The model's own settings: a two-way speed as a switch, any other as
        // segments like the efforts.
        if !parts.settings.is_empty() {
            ui.separator();
        }
        for &index in &parts.settings {
            let option = &options[index];
            let value = match composer_style::switch_parts(option) {
                Some((off, on)) => {
                    let mut value = None;
                    ui.column().w_fill().p(4).children(|ui| {
                        value = switch_row(ui, look, option, "zap", off, on);
                    });
                    value
                }
                None => effort_control(ui, look, option),
            };
            if let Some(value) = value {
                changed = Some((option.id.clone(), value));
            }
        }
        changed
    }
    pub(super) fn caption(
        &self,
        ui: &mut Ui<'_>,
        look: &PickerLook,
        models: Option<&arco_proto::ConfigOption>,
        shown: Option<usize>,
    ) {
        // A model's caption: its short name, then what its brackets and the agent say of it.
        let caption = |choice: &arco_proto::ConfigChoice| {
            let (title, suffix) = name_parts(&choice.name);
            let description = model_description(suffix, choice.description.as_deref());
            if description.starts_with(title) {
                return description;
            }
            model_description(title, Some(&description))
        };
        let shown = models
            .zip(shown)
            .map(|(option, at)| caption(&option.choices[at]));
        if let Some(shown) = shown.filter(|shown| !shown.is_empty()) {
            ui.separator();
            picker_foot(ui, look, &shown, self.width);
        }
    }
}
