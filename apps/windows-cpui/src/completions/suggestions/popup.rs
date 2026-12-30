use super::*;
use crate::instance::ScopedKey;

/// As wide as the message, within the window.
pub(in crate::completions) fn width(ui: &Ui<'_>, input: &Response) -> f32 {
    let room = ui.window_size().0 - 32.;
    input.rect().w.min(room).clamp(190., 420.)
}

/// Shows something above the message. Returns whether it stays open.
pub(in crate::completions) fn popup<'a>(
    ui: &mut Ui<'a>,
    input: &Response,
    width: f32,
    label: &str,
    content: impl FnOnce(&mut Ui<'a>),
) -> bool {
    let mut open = true;
    ui.scoped_key("composer-completion-popup", |ui| {
        ui.popover(input)
            .open(&mut open)
            .side(cpui::Side::Top)
            .align(cpui::Align::Start)
            .w(width)
            .compact()
            .dialog(label)
            .children(content);
    });
    open
}

impl Suggestions<'_> {
    pub(super) fn show(&self, ui: &mut Ui<'_>, state: &mut State) -> Shown {
        let Self { trigger, input, .. } = *self;
        let mut shown = Shown {
            picked: state.accept.then_some(state.active),
            ..Default::default()
        };
        state.accept = false;
        let width = width(ui, input);
        let max_height = (ui.window_size().1 - 190.).clamp(92., 276.);
        let loading = state.targets_pending
            || state.fetching_commands
            || (!trigger.command && (state.files_pending || state.file_due.is_some()));
        let open = popup(ui, input, width, assets::t("composer.commands"), |ui| {
            ui.column().w_fill().p(6).gap(5).children(|ui| {
                self.tabs(ui, state, loading);
                ui.separator();
                if state.calls_off {
                    shown.allow_calls = calls_off(ui);
                }
                if !state.choices.is_empty() {
                    if let Some(index) = self.list(ui, state, max_height) {
                        shown.picked = Some(index);
                    }
                } else if !loading && !state.calls_off {
                    self.empty(ui, state);
                }
                shown.load_commands = self.load_button(ui, state, loading);
                self.footer(ui, state);
            });
        });
        shown.closed = !open;
        shown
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
                (1, assets::t("settings.agents")),
                (2, tr("文件", "Files")),
                (3, tr("技能", "Skills")),
            ]
        };
        ui.row().w_fill().gap(2).items_center().children(|ui| {
            for &(tab, label) in tabs {
                if tab == 1 && state.calls == Calls::Never {
                    continue;
                }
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
            Entry::Agent(id) => (id.as_str(), true, assets::t("composer.agent")),
            Entry::Skill => ("sparkles", false, tr("技能", "Skill")),
            Entry::Workflow(_) => ("git-fork", false, assets::t("workflow.templates")),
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
    fn footer(&self, ui: &mut Ui<'_>, state: &State) {
        let Self {
            agent_name,
            trigger,
            zh,
            ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let active = state.choices.get(state.active);
        let error = [&state.error_commands, &state.error, &state.file_error]
            .into_iter()
            .find(|error| !error.is_empty());
        if let Some(error) = error {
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
                } else if active.is_some_and(|choice| matches!(choice.kind, Entry::Agent(_))) {
                    ui.text(assets::t("composer.agentsHint"))
                        .text_size(11.)
                        .muted()
                        .truncate();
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
/// Stands in for the agents where the user switched child sessions off.
pub(crate) fn calls_off(ui: &mut Ui<'_>) -> bool {
    let mut allow = false;
    ui.row()
        .w_fill()
        .px(10)
        .py(6)
        .gap(8)
        .items_center()
        .children(|ui| {
            ui.text(assets::t("composer.agentsOff"))
                .text_sm()
                .muted()
                .w_fill();
            allow = ui
                .button(assets::t("option.childSessionsOn"))
                .small()
                .clicked();
        });
    allow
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
