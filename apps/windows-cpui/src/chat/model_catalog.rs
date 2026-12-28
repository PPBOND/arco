use super::{Key, PickerLook, Ui, assets, more_row, split_models};

pub(super) const MORE_ROW: f32 = 32.;
pub(super) const MORE_HEADING: f32 = 22.;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum MoreRow {
    Heading(usize),
    Model(usize),
}

#[derive(Default)]
pub(crate) struct ModelCatalog {
    pub(super) names: Vec<String>,
    pub(super) value: Option<String>,
    pub(super) current: Option<usize>,
    pub(super) keep_qualifier: bool,
    pub(super) main: Vec<usize>,
    pub(super) more: Vec<usize>,
    pub(super) query: Option<String>,
    pub(super) rows: Vec<MoreRow>,
    pub(super) height: f32,
    pub(super) focus: Option<usize>,
}

impl crate::application::Product {
    pub(crate) fn replace_options(&mut self, mut options: Vec<arco_proto::ConfigOption>) {
        crate::options::localize(&mut options);
        self.model_catalog = ModelCatalog::default();
        self.options = options;
        self.options_snapshot_revision += 1;
    }
}

impl ModelCatalog {
    pub(super) fn prepare(&mut self, option: &arco_proto::ConfigOption) {
        if self.value.is_some()
            && self.names.len() == option.choices.len()
            && self.value.as_deref() == Some(option.current_value.as_str())
        {
            return;
        }
        if self.value.is_none() || self.names.len() != option.choices.len() {
            self.names = option
                .choices
                .iter()
                .map(|choice| {
                    format!(
                        "{}\n{}\n{}\n{}",
                        choice.name,
                        choice.value,
                        choice.group.as_deref().unwrap_or_default(),
                        choice.description.as_deref().unwrap_or_default()
                    )
                    .to_lowercase()
                })
                .collect();
        }
        self.value = Some(option.current_value.clone());
        self.current = option
            .choices
            .iter()
            .position(|choice| choice.value == option.current_value);
        self.keep_qualifier = self.current.is_some_and(|at| {
            let name = &option.choices[at].name;
            let short = super::chip_model(name);
            short != name
                && option
                    .choices
                    .iter()
                    .any(|other| other.name != *name && super::chip_model(&other.name) == short)
        });
        (self.main, self.more) = split_models(option.choices.len(), self.current);
        self.query = None;
        self.focus = None;
    }

    pub(super) fn filter(&mut self, option: &arco_proto::ConfigOption, query: &str) -> bool {
        if self.query.as_deref() == Some(query) {
            return false;
        }
        self.query = Some(query.into());
        let query = query.to_lowercase();
        self.rows.clear();
        self.height = 0.;
        self.focus = None;
        let mut group = None;
        for &at in &self.more {
            if !self.names[at].contains(&query) {
                continue;
            }
            let next = option.choices[at]
                .group
                .as_deref()
                .filter(|name| !name.is_empty());
            if next.is_some() && next != group {
                self.rows.push(MoreRow::Heading(at));
                self.height += MORE_HEADING;
            }
            group = next;
            self.rows.push(MoreRow::Model(at));
            self.height += MORE_ROW;
        }
        true
    }

    pub(super) fn neighbor(&self, from: Option<usize>, down: bool) -> Option<usize> {
        let count = self.rows.len();
        if count == 0 {
            return None;
        }
        let step = |at| {
            if down {
                (at + 1) % count
            } else {
                (at + count - 1) % count
            }
        };
        let at = step(from.unwrap_or(if down { count - 1 } else { 0 }));
        Some(if matches!(self.rows[at], MoreRow::Heading(_)) {
            step(at)
        } else {
            at
        })
    }
}

pub(super) struct MoreModels<'a> {
    pub(super) mark: &'a cpui::Bitmap,
    pub(super) option: &'a arco_proto::ConfigOption,
    pub(super) width: f32,
}

pub(super) fn more_models(
    ui: &mut Ui<'_>,
    look: &PickerLook,
    list: &MoreModels<'_>,
    catalog: &mut ModelCatalog,
    search: &mut String,
) -> Option<usize> {
    let searchable = catalog.more.len() > 12;
    let mut selection = ModelFocus::default();
    ui.column().w(list.width).children(|ui| {
        let navigating = ui.input().preedit.is_empty();
        let down = navigating && ui.take_key(Key::Down);
        let up = navigating && ui.take_key(Key::Up);
        if searchable {
            ui.column().w_fill().px(6).pb(6).children(|ui| {
                ui.text_input(search)
                    .placeholder(assets::t("composer.searchModels"))
                    .w_fill()
                    .autofocus();
            });
        }
        let filtered = catalog.filter(list.option, if searchable { search.as_str() } else { "" });
        if catalog.rows.is_empty() {
            ui.row().w_fill().h(32).px(8).items_center().children(|ui| {
                ui.text(assets::t("find.noResults"))
                    .text_size(12.)
                    .text_color(look.muted);
            });
            return;
        }
        let target = catalog.focus;
        let shown = ui
            .list(catalog.rows.len())
            .estimated_row_height(MORE_ROW)
            .h(catalog.height.min(240.))
            .row_key(|index| catalog.rows[index])
            .show(|ui, index| selection.row(ui, look, list, catalog.rows[index], index, target));
        if down || up {
            catalog.focus = catalog.neighbor(target.or(selection.focused), down);
        } else if selection.focused == target {
            catalog.focus = None;
        }
        if let Some(index) = catalog.focus.or(target) {
            ui.scroll_to_row(&shown, index);
            if catalog.focus.is_some() {
                ui.waker().wake();
            }
        } else if filtered {
            ui.set_top_row(&shown, 0, 0.);
        }
        model_note(ui, list, look, selection.lit);
    });
    selection.picked
}

#[derive(Default)]
struct ModelFocus {
    picked: Option<usize>,
    lit: Option<usize>,
    focused: Option<usize>,
}
impl ModelFocus {
    fn row(
        &mut self,
        ui: &mut Ui<'_>,
        look: &PickerLook,
        list: &MoreModels<'_>,
        entry: MoreRow,
        index: usize,
        target: Option<usize>,
    ) {
        match entry {
            MoreRow::Heading(at) => {
                let heading = list.option.choices[at].group.as_deref().unwrap_or_default();
                ui.row()
                    .w_fill()
                    .h(MORE_HEADING)
                    .px(8)
                    .items_end()
                    .children(|ui| {
                        ui.text(heading)
                            .text_size(11.)
                            .font_medium()
                            .text_color(look.muted)
                            .w_fill()
                            .truncate();
                    });
            }
            MoreRow::Model(at) => {
                let claude = list.option.choices[at]
                    .value
                    .starts_with("claude/")
                    .then(|| assets::icon_color_at(ui, "claude", true, look.strong, 16.));
                let (row, highlighted) = more_row(
                    ui,
                    look,
                    claude.as_ref().unwrap_or(list.mark),
                    &list.option.choices[at].name,
                    false,
                    list.width,
                );
                if target == Some(index) {
                    ui.focus(&row);
                }
                if ui.is_focused(&row) {
                    self.focused = Some(index);
                }
                if row.clicked() {
                    self.picked = Some(at);
                }
                if highlighted {
                    self.lit = Some(at);
                }
            }
        }
    }
}
fn model_note(ui: &mut Ui<'_>, list: &MoreModels<'_>, look: &PickerLook, lit: Option<usize>) {
    if let Some(note) = lit
        .map(|at| &list.option.choices[at])
        .map(|choice| {
            choice
                .description
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&choice.value)
        })
        .filter(|note| !note.is_empty())
    {
        ui.separator();
        ui.column().w_fill().px(8).pt(6).pb(4).children(|ui| {
            ui.text(note)
                .text_size(12.)
                .text_color(look.muted)
                .w(list.width - 16.)
                .line_clamp(2);
        });
    }
}
