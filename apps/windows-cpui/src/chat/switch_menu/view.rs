use super::*;

impl MenuView<'_> {
    pub(super) fn show(&self, ui: &mut Ui<'_>, state: &mut SwitchMenu, busy: bool) -> MenuAction {
        let mut action = MenuAction::default();
        let zh = self.zh;
        let page = state.page.clone().unwrap_or_default();
        ui.column().w_fill().p(4).gap(2).children(|ui| {
            if busy {
                ui.text(if zh {
                    "当前消息正在处理，请稍后再切换"
                } else {
                    "A message is pending"
                })
                .text_sm()
                .w_fill();
                return;
            }
            if page.is_empty() {
                self.agent_list(ui, state, &mut action);
            } else if !self.model_page(ui, state, &page, &mut action) {
                return;
            }
            if !state.error.is_empty() {
                ui.text(&state.error).text_sm().w_fill();
                if ui.button(assets::t("common.retry")).small().clicked() {
                    if !page.is_empty() {
                        action.prepare = Some(page.to_owned());
                    } else {
                        action.reload = true;
                    }
                }
            }
        });
        action
    }

    fn agent_list(&self, ui: &mut Ui<'_>, state: &mut SwitchMenu, action: &mut MenuAction) {
        let Self {
            zh,
            direct,
            agents,
            can_cancel,
            ..
        } = *self;
        if !direct
            && switch_row_link(
                ui,
                if zh { "返回模型" } else { "Back to models" },
                "",
                "arrow-left",
                false,
            )
        {
            state.page = None;
        }

        ui.menu_label(if zh {
            "切换智能体"
        } else {
            "Switch agent"
        });
        ui.scroll().w_fill().max_h(300).children(|ui| {
            for agent in agents {
                self.agent_row(ui, state, agent);
            }
            if agents.is_empty() {
                ui.text(if zh {
                    "暂无可用智能体，请检查设置"
                } else {
                    "No available agents. Check settings."
                })
                .text_sm()
                .w_fill();
            }
        });
        if can_cancel {
            action.cancel = cancel_switch(ui, zh);
        }
    }

    fn agent_row(&self, ui: &mut Ui<'_>, state: &mut SwitchMenu, agent: &AgentInfo) {
        let Self {
            direct, current, ..
        } = *self;
        let AgentInfo { id, name, auth, .. } = agent;
        let detail = self.agent_detail(state, agent);
        if auth.state == arco_proto::AuthState::Required {
            let icon = assets::icon_color_at(ui, id, true, ui.theme().muted_foreground, 16.);
            ui.menu_item(name)
                .icon(&icon)
                .description(crate::settings::agents::services::lacks(id))
                .disabled(true)
                .clicked();
        } else if ui.key(("switch-agent", id), |ui| {
            switch_row_link(ui, name, &detail, id, true)
        }) {
            if id == current && !direct {
                state.page = None;
            } else {
                state.page = Some(id.clone());
                state.search.clear();
                state.error.clear();
                if state.prepared_for.as_ref().is_some_and(|p| p != id) {
                    state.cancel_request();
                }
            }
        }
    }

    fn agent_detail(&self, state: &SwitchMenu, agent: &AgentInfo) -> String {
        let Self {
            zh,
            current,
            draft_target,
            ..
        } = *self;
        let id = &agent.id;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let mut detail = agent.auth.account.clone().unwrap_or_default();
        if id != current
            && !state.loading
            && !state.targets.iter().any(|t| t.target.agent_id == *id)
        {
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(tr(
                "首次打开可能启动智能体",
                "May start agent on first open",
            ));
        }
        let badge = if draft_target.is_some_and(|t| t.agent_id == *id) {
            tr("已选择", "Selected")
        } else if id == current {
            tr("当前", "Current")
        } else {
            ""
        };
        if !badge.is_empty() {
            if !detail.is_empty() {
                detail.push_str(" · ");
            }
            detail.push_str(badge);
        }
        detail
    }

    fn model_page(
        &self,
        ui: &mut Ui<'_>,
        state: &mut SwitchMenu,
        page: &str,
        action: &mut MenuAction,
    ) -> bool {
        let Self {
            agents, width, zh, ..
        } = *self;
        let Some(AgentInfo { name, auth, .. }) = agents.iter().find(|a| a.id == page) else {
            state.page = Some(String::new());
            return false;
        };
        state.list.open(&state.targets, page);
        let look = PickerLook::models(ui, width, state.list.rated);
        let models = state.list.models();
        let profile = models
            .first()
            .and_then(|m| state.targets[m.at].target.account.as_deref())
            .or(auth.account.as_deref());
        let mark = assets::icon_color_at(ui, page, true, look.strong, 16.);
        if picker_title(ui, &look, width, (name, profile)) {
            state.page = Some(String::new());
            state.search.clear();
            if state.loading || !state.error.is_empty() {
                state.cancel_request();
            }
            state.error.clear();
            return false;
        }
        ui.separator();
        if auth.state == arco_proto::AuthState::Required {
            let lacks = crate::settings::agents::services::lacks(page);
            ui.text(lacks).text_sm().muted();
            return false;
        }
        let tried = state.prepared_for.as_deref() == Some(page);
        // A cached Dario catalogue is already scoped to this workspace and
        // adapter version. Preparing again can create a fresh native session.
        let cached = page == "dario" && state.list.has_access;
        if state.error.is_empty() && !state.loading && !tried && !cached {
            action.prepare = Some(page.to_owned());
        }
        if !models.is_empty() {
            self.models(ui, state, &mark, &look, action);
        } else if state.error.is_empty() {
            if state.loading || !tried {
                picker_loading(ui, &look, width, &mark);
            } else if retry_empty(ui, zh) {
                action.prepare = Some(page.to_owned());
            }
        }
        true
    }

    fn models(
        &self,
        ui: &mut Ui<'_>,
        state: &mut SwitchMenu,
        mark: &cpui::Bitmap,
        look: &PickerLook,
        action: &mut MenuAction,
    ) {
        let Self { width, zh, .. } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let selected = self
            .draft_target
            .filter(|t| state.page.as_deref() == Some(t.agent_id.as_str()))
            .and_then(|t| state.target_index(t))
            .or(state.list.active);
        let SwitchMenu {
            search,
            targets,
            list,
            ..
        } = state;
        model_filter(ui, search, list.models().len());
        let filtered = list.search(search);
        let targets = &*targets;
        let count = list.count();
        let target = list.focus;
        let mut focused = None;
        picker_head(ui, look, assets::t("composer.model"));
        let selected = selected.map(|at| &targets[at]);
        let mut caption = selected.and_then(|m| m.description.as_deref());
        let mut paint = |ui: &mut Ui<'_>, index: usize| {
            let entry = list.found(index);
            let row = &targets[entry.at];
            let model = &row.target;
            let detail = row.description.as_deref().unwrap_or_else(|| {
                if model.model.eq_ignore_ascii_case(&model.label)
                    || (model.agent_id == "magpie" && model.model.starts_with("claude/claude-"))
                {
                    ""
                } else {
                    &model.model
                }
            });
            let response = self.model_row(ui, (model, &entry.choice), detail, mark, look);
            if target == Some(index) {
                ui.focus(&response.row);
            }
            if ui.is_focused(&response.row) {
                focused = Some(index);
            }
            if response.lit {
                caption = Some(if detail.is_empty() {
                    &model.label
                } else {
                    detail
                });
            }
            if response.row.clicked() {
                action.picked = Some(
                    self.draft_target
                        .filter(|t| t.same_model(model))
                        .unwrap_or(model)
                        .clone(),
                );
                if row.settings.is_none()
                    && (model.agent_id == "dario"
                        || list
                            .models()
                            .iter()
                            .any(|m| targets[m.at].settings.is_some()))
                {
                    if model.agent_id != "dario" {
                        action.prepare = Some(model.agent_id.clone());
                    }
                } else if row.settings.as_ref().is_none_or(Vec::is_empty) {
                    ui.close_popover();
                }
            }
        };
        if count == 0 {
            ui.text(assets::t("find.noResults")).text_sm().muted();
        } else if count < 8 {
            // A short list sizes itself to the descriptions and the user's text scale.
            ui.scroll().w_fill().max_h(260).gap(0).children(|ui| {
                for index in 0..count {
                    paint(ui, index);
                }
            });
        } else {
            let shown = ui
                .list(count)
                .estimated_row_height(44.)
                .h(260.)
                .row_key(|index| list.found(index).at)
                .show(paint);
            let navigating = ui.input().preedit.is_empty();
            let down = navigating && ui.take_key(super::super::Key::Down);
            let up = navigating && ui.take_key(super::super::Key::Up);
            if down || up {
                let from = target.or(focused);
                list.focus = Some(if down {
                    from.map_or(0, |i| (i + 1) % count)
                } else {
                    (from.unwrap_or(0) + count - 1) % count
                });
            } else if target == focused {
                list.focus = None;
            }
            if let Some(index) = list.focus.or(target) {
                ui.scroll_to_row(&shown, index);
                if list.focus.is_some() {
                    ui.waker().wake();
                }
            } else if filtered {
                ui.set_top_row(&shown, 0, 0.);
            }
        }
        if let Some(row) = selected
            && row.target.agent_id == "dario"
            && row.settings.is_none()
            && self.draft_target.is_some_and(|t| t.same_model(&row.target))
        {
            ui.separator();
            if ui
                .button(tr("加载此模型的推理设置", "Load reasoning settings"))
                .small()
                .ghost()
                .clicked()
            {
                action.prepare = Some(row.target.agent_id.clone());
            }
        }
        if let Some(row) = selected
            && let Some(settings) = &row.settings
        {
            let target = self
                .draft_target
                .filter(|t| t.same_model(&row.target))
                .unwrap_or(&row.target);
            // Copied only where the user has chosen something else.
            let mut options = std::borrow::Cow::Borrowed(settings.as_slice());
            for (at, option) in settings.iter().enumerate() {
                let value = target.inference.get(&option.id);
                if let Some(value) = value.filter(|value| **value != option.current_value) {
                    options.to_mut()[at].current_value.clone_from(value);
                }
            }
            let mut parts = super::super::composer_style::chip(&options);
            parts.settings = options
                .iter()
                .enumerate()
                .filter_map(|(i, o)| (o.category == arco_proto::ConfigCategory::Other).then_some(i))
                .collect();
            if parts.effort.is_some() {
                ui.separator();
            }
            if let Some((id, value)) =
                super::super::model::ModelMenu::settings(&parts, ui, look, &options)
            {
                let mut target = target.clone();
                target.inference.insert(id, value);
                action.picked = Some(target);
            }
        }
        ui.separator();
        picker_foot(
            ui,
            look,
            caption.unwrap_or(tr("选择后，下次发送时切换", "Switches on your next send")),
            width - 8.,
        );
    }

    fn model_row(
        &self,
        ui: &mut Ui<'_>,
        (model, choice): (&Target, &arco_proto::ConfigChoice),
        detail: &str,
        mark: &cpui::Bitmap,
        look: &PickerLook,
    ) -> super::super::picker::RowState {
        let Self {
            draft_target,
            current,
            native_model,
            ..
        } = *self;
        let checked = draft_target.map_or_else(
            || current == model.agent_id && native_model == Some(model.model.as_str()),
            |t| t.same_model(model),
        );
        ui.key((&model.agent_id, &model.option_id, &model.model), |ui| {
            picker_row(ui, look, mark, choice, PickerEntry::Model(detail), checked)
        })
    }
}

fn model_filter(ui: &mut Ui<'_>, search: &mut String, count: usize) {
    if count > 6 || !search.is_empty() {
        ui.column().p(4).w_fill().children(|ui| {
            ui.text_input(search)
                .placeholder(assets::t("composer.searchModels"))
                .w_fill()
                .response();
        });
    }
}
fn retry_empty(ui: &mut Ui<'_>, zh: bool) -> bool {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let mut retry = false;
    ui.row().w_fill().items_center().p(8).gap(8).children(|ui| {
        ui.text(tr(
            "此智能体未返回可用模型",
            "No models reported by this agent",
        ))
        .text_sm()
        .muted()
        .w_fill();
        if ui.button(assets::t("common.retry")).small().clicked() {
            retry = true;
        }
    });
    retry
}
/// Back to the model that the conversation has.
fn cancel_switch(ui: &mut Ui<'_>, zh: bool) -> bool {
    let label = if zh { "取消切换" } else { "Cancel switch" };
    ui.separator();
    let undo = assets::icon_color_at(ui, "undo-2", false, ui.theme().muted_foreground, 14.);
    if ui
        .button(label)
        .icon(&undo)
        .icon_size(14.)
        .small()
        .ghost()
        .clicked()
    {
        ui.close_popover();
        return true;
    }
    false
}
