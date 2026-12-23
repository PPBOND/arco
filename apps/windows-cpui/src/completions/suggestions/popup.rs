use super::*;
use crate::instance::ScopedKey;

impl Suggestions<'_> {
    pub(super) fn show(&self, ui: &mut Ui<'_>, state: &mut State) -> (Option<usize>, bool, bool) {
        let Self {
            trigger,
            model_query,
            input,
            ..
        } = *self;
        let mut load_commands = false;
        let mut picked = state.accept.then_some(state.active);
        state.accept = false;
        let mut open = true;
        let width = input
            .rect()
            .w
            .min(ui.window_size().0 - 32.)
            .clamp(190., 420.);
        let max_height = (ui.window_size().1 - 190.).clamp(92., 276.);
        let loading = state.targets_pending
            || state.fetching_commands
            || (!trigger.command
                && (state.files_pending
                    || state.file_due.is_some()
                    || model_query && state.models.is_none()));
        ui.scoped_key("composer-completion-popup", |ui| {
            ui.popover(input)
                .open(&mut open)
                .side(cpui::Side::Top)
                .align(cpui::Align::Start)
                .w(width)
                .compact()
                .dialog(assets::t("composer.commands"))
                .children(|ui| {
                    ui.column().w_fill().p(6).gap(5).children(|ui| {
                        self.tabs(ui, state, loading);
                        ui.separator();
                        if !state.choices.is_empty() {
                            if let Some(index) = self.list(ui, state, max_height) {
                                picked = Some(index);
                            }
                        } else if !loading {
                            self.empty(ui, state);
                        }
                        load_commands = self.load_button(ui, state, loading);
                        self.footer(ui, state);
                    });
                });
        });
        (picked, open, load_commands)
    }

    fn tabs(&self, ui: &mut Ui<'_>, state: &mut State, loading: bool) {
        let Self {
            zh, trigger, input, ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let muted = ui.theme().muted_foreground;
        let tabs: &[(usize, &str)] = if trigger.command {
            &[
                (0, tr("全部", "All")),
                (3, tr("技能", "Skills")),
                (4, tr("命令", "Commands")),
            ]
        } else {
            &[
                (0, tr("全部", "All")),
                (1, tr("模型", "Models")),
                (2, tr("文件", "Files")),
                (3, tr("技能", "Skills")),
            ]
        };
        ui.row().w_fill().gap(2).items_center().children(|ui| {
            for &(tab, label) in tabs {
                let button = ui.button(label).small();
                let clicked = if state.tab == tab {
                    button.clicked()
                } else {
                    button.ghost().clicked()
                };
                if clicked {
                    state.tab = tab;
                    state.active = 0;
                    state.dirty = true;
                    state.reveal = true;
                    ui.focus(input);
                }
            }
            ui.spacer();
            if loading {
                crate::activity::loading(ui, 12.);
            }
            let icon = assets::icon_color_at(ui, "x", false, muted, 13.);
            let close = tr("关闭候选", "Close suggestions");
            if ui
                .button(close)
                .small()
                .ghost()
                .icon(&icon)
                .icon_only()
                .tooltip(close)
                .clicked()
            {
                ui.close_popover();
            }
        });
    }

    fn list(&self, ui: &mut Ui<'_>, state: &mut State, max_height: f32) -> Option<usize> {
        let mut picked = None;
        let ink = ui.theme().foreground;
        let muted = ui.theme().muted_foreground;
        let accent = assets::color(&assets::current_palette()["primary"]);
        let list = ui
            .list(state.choices.len())
            .row_height(46)
            .h((state.choices.len() as f32 * 46.).min(max_height))
            .show(|ui, i| {
                let choice = &state.choices[i];
                let response = self.choice(ui, choice, i == state.active, (ink, muted, accent));
                if !choice.detail.is_empty() {
                    ui.tooltip(&response, &choice.detail);
                }
                if response.clicked() {
                    picked = Some(i);
                }
            });
        if state.reveal {
            ui.set_top_row(&list, state.active.saturating_sub(2), 0.);
            state.reveal = false;
        }
        picked
    }

    fn choice(
        &self,
        ui: &mut Ui<'_>,
        choice: &Choice,
        active: bool,
        (ink, muted, accent): (cpui::Color, cpui::Color, cpui::Color),
    ) -> Response {
        let (icon, brand, category) = self.icon(choice);
        let mark = assets::icon_color_at(ui, icon, brand, if active { accent } else { muted }, 16.);
        ui.action_row(&choice.label, Some(active), |ui, response| {
            let bg = if active {
                ink.alpha(0.085)
            } else if response.hovered() {
                ink.alpha(0.045)
            } else {
                ink.alpha(0.)
            };
            ui.row()
                .w_fill()
                .h(44)
                .px(10)
                .gap(10)
                .items_center()
                .rounded(7)
                .bg(bg)
                .children(|ui| {
                    ui.image(&mark).size(16, 16);
                    choice_label(ui, choice, ink);
                    ui.text(category).text_size(11.).muted();
                });
        })
    }
    fn icon<'a>(&self, choice: &'a Choice) -> (&'a str, bool, &'static str) {
        let zh = self.zh;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        match &choice.kind {
            Entry::Model(t) => (t.agent_id.as_str(), true, tr("模型", "Model")),
            Entry::Load(id) => (id.as_str(), true, tr("智能体", "Agent")),
            Entry::Skill => ("sparkles", false, tr("技能", "Skill")),
            Entry::Command => ("square-terminal", false, tr("命令", "Command")),
            Entry::File(_) => (
                if choice.label.contains('.') {
                    "file-text"
                } else {
                    "folder"
                },
                false,
                tr("文件", "File"),
            ),
        }
    }
    fn empty(&self, ui: &mut Ui<'_>, state: &State) {
        let Self {
            zh,
            agent_name,
            trigger,
            ..
        } = *self;
        ui.column().w_fill().p(10).gap(4).children(|ui| {
            let msg = if trigger.query.is_empty() && (trigger.command || state.tab == 3) {
                if zh {
                    format!("{agent_name} 暂未提供可用技能或命令")
                } else {
                    format!("No skills or commands reported by {agent_name}")
                }
            } else {
                assets::t("find.noResults").to_owned()
            };
            ui.text(msg).text_sm().muted().w_fill();
        });
    }
    fn load_button(&self, ui: &mut Ui<'_>, state: &State, loading: bool) -> bool {
        let Self {
            owner,
            trigger,
            can_target,
            zh,
            ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let mut load_commands = false;
        if !loading
            && (trigger.command || state.tab == 3)
            && !owner.agent.is_empty()
            && (state.choices.is_empty() || can_target && state.targets.is_empty())
        {
            let label = tr("加载命令", "Load commands");
            ui.row()
                .w_fill()
                .px(6)
                .gap(6)
                .items_center()
                .children(|ui| {
                    load_commands = ui.button(label).small().clicked();
                    ui.text(tr("可能启动智能体", "May start the agent"))
                        .muted()
                        .text_size(11.)
                        .w_fill()
                        .truncate();
                });
        }
        load_commands
    }
    fn footer(&self, ui: &mut Ui<'_>, state: &mut State) {
        let Self {
            agent_name,
            model_query,
            trigger,
            input,
            zh,
            ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        if !state.error.is_empty() || !state.error_commands.is_empty() {
            let error = if !state.error_commands.is_empty() {
                &state.error_commands
            } else {
                &state.error
            };
            ui.text(error).text_size(11.).muted().truncate().w_fill();
        }
        ui.separator();
        ui.row()
            .w_fill()
            .px(6)
            .h(21)
            .items_center()
            .gap(6)
            .children(|ui| {
                if trigger.command || state.tab == 3 {
                    ui.text(agent_name).text_size(11.).muted().truncate();
                } else if model_query
                    && !trigger.query.is_empty()
                    && ui
                        .button(tr("保留原文", "Keep literal"))
                        .ghost()
                        .small()
                        .clicked()
                {
                    state.dismissed = Some(trigger.clone());
                    ui.focus(input);
                }
                ui.spacer();
                ui.text(tr(
                    "↑ ↓ 选择   ↵ 确认   Esc 关闭",
                    "↑ ↓ Select   ↵ Choose   Esc Close",
                ))
                .text_size(11.)
                .muted();
            });
    }
}
fn choice_label(ui: &mut Ui<'_>, choice: &Choice, ink: cpui::Color) {
    ui.column().w_fill().gap(1).children(|ui| {
        ui.text(&choice.label)
            .text_color(ink)
            .font_medium()
            .text_size(13.)
            .truncate()
            .w_fill();
        if !choice.detail.is_empty() {
            ui.text(&choice.detail)
                .text_size(11.)
                .muted()
                .truncate()
                .w_fill();
        }
    });
}
