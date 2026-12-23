use super::*;

impl MenuView<'_> {
    pub(super) fn show(&self, ui: &mut Ui<'_>, state: &mut SwitchMenu, busy: bool) -> MenuAction {
        let mut action = MenuAction::default();
        let zh = self.zh;
        let page = state.page.clone().unwrap_or_default();
        ui.column().w_fill().p(5).gap(2).children(|ui| {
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
            can_restore,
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
        if can_restore {
            action.restore = restore_mention(ui, zh);
        }
    }

    fn agent_row(&self, ui: &mut Ui<'_>, state: &mut SwitchMenu, agent: &SwitchAgent) {
        let Self {
            direct, current, ..
        } = *self;
        let (id, name, _, auth) = agent;
        let detail = self.agent_detail(state, agent);
        if *auth == arco_proto::AuthState::Required {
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
                    state.request += 1;
                    state.loading = false;
                    state.prepared_for = None;
                }
            }
        }
    }

    fn agent_detail(&self, state: &SwitchMenu, agent: &SwitchAgent) -> String {
        let Self {
            zh,
            current,
            draft_target,
            ..
        } = *self;
        let (id, _, account, _) = agent;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let mut detail = account.clone().unwrap_or_default();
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
            look, agents, zh, ..
        } = *self;
        let Some((_, name, account, auth)) = agents.iter().find(|a| a.0 == page) else {
            state.page = Some(String::new());
            return false;
        };
        let models: Vec<_> = state
            .targets
            .iter()
            .filter(|m| m.target.agent_id == page)
            .collect();
        let profile = models
            .first()
            .and_then(|m| m.target.account.as_deref())
            .or(account.as_deref());
        let mark = assets::icon_color_at(ui, page, true, look.strong, 16.);
        if self.heading(ui, name, profile) {
            state.page = Some(String::new());
            state.search.clear();
            if state.loading || !state.error.is_empty() {
                state.request += 1;
                state.loading = false;
                state.prepared_for = None;
            }
            state.error.clear();
        }
        ui.separator();
        if state.page.as_deref() != Some(page) {
            return false;
        }
        if *auth == arco_proto::AuthState::Required {
            let lacks = crate::settings::agents::services::lacks(page);
            ui.text(lacks).text_sm().muted();
            return false;
        }
        let tried = state.prepared_for.as_deref() == Some(page);
        // A cached Dario catalogue is already scoped to this workspace and
        // adapter version. Preparing again can create a fresh native session.
        let cached = page == "dario" && models.iter().any(|row| row.access_mode.is_some());
        if state.error.is_empty() && !state.loading && !tried && !cached {
            action.prepare = Some(page.to_owned());
        }
        if !models.is_empty() {
            self.models(ui, &mut state.search, &mark, models, action);
        } else if state.error.is_empty() {
            if state.loading || !tried {
                self.loading(ui, &mark);
            } else if retry_empty(ui, zh) {
                action.prepare = Some(page.to_owned());
            }
        }
        true
    }

    fn heading(&self, ui: &mut Ui<'_>, name: &str, profile: Option<&str>) -> bool {
        let Self { look, zh, .. } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        let mut clicked = false;
        let back = assets::icon_color_at(ui, "arrow-left", false, look.secondary, 14.);
        let close = assets::icon_color_at(ui, "x", false, look.secondary, 14.);
        ui.row()
            .w_fill()
            .items_center()
            .px(3)
            .py(3)
            .gap(7)
            .children(|ui| {
                let previous = tr("返回智能体", "Back to agents");
                if ui
                    .button(previous)
                    .ghost()
                    .small()
                    .icon(&back)
                    .icon_size(14.)
                    .icon_only()
                    .tooltip(previous)
                    .clicked()
                {
                    clicked = true;
                }
                ui.text(name).font_medium().text_size(14.).truncate();
                self.profile_badge(ui, profile);
                ui.spacer();
                let done = tr("关闭模型菜单", "Close model menu");
                if ui
                    .button(done)
                    .small()
                    .ghost()
                    .icon(&close)
                    .icon_size(14.)
                    .icon_only()
                    .tooltip(done)
                    .clicked()
                {
                    ui.close_popover();
                }
            });
        clicked
    }
    fn profile_badge(&self, ui: &mut Ui<'_>, profile: Option<&str>) {
        let Self { look, width, .. } = *self;
        if let Some(profile) = profile.filter(|a| !a.is_empty() && width > 300.) {
            ui.row()
                .max_w((width * 0.36).floor())
                .rounded(10)
                .bg(look.strong.alpha(0.055))
                .px(8)
                .py(3)
                .children(|ui| {
                    ui.text(profile).text_size(11.).muted().truncate();
                });
        }
    }

    fn loading(&self, ui: &mut Ui<'_>, mark: &cpui::Bitmap) {
        let Self {
            look, width, zh, ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        ui.column().w_fill().p(10).gap(10).children(|ui| {
            ui.row().w_fill().items_center().gap(8).children(|ui| {
                ui.image(mark).size(16, 16);
                ui.text(tr("正在获取可用模型…", "Looking up available models…"))
                    .text_sm()
                    .muted();
            });
            for percent in [0.42, 0.6, 0.5] {
                ui.row()
                    .w_fill()
                    .h(22)
                    .items_center()
                    .gap(10)
                    .children(|ui| {
                        ui.column()
                            .w(16)
                            .h(16)
                            .rounded(8)
                            .bg(look.bar_off)
                            .children(|_| {});
                        ui.column()
                            .w(width * percent)
                            .h(9)
                            .rounded(4)
                            .bg(look.bar_off)
                            .children(|_| {});
                    });
            }
        });
    }

    fn models(
        &self,
        ui: &mut Ui<'_>,
        search: &mut String,
        mark: &cpui::Bitmap,
        models: Vec<&ModelTarget>,
        action: &mut MenuAction,
    ) {
        let Self {
            width, look, zh, ..
        } = *self;
        let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
        model_filter(ui, search, models.len());
        let query = search.trim().to_lowercase();
        let look = PickerLook {
            row: width - 26.,
            compact: true,
            meters: width >= 330.
                && models
                    .iter()
                    .any(|m| model_rating(&m.target.model, &m.target.label).is_some()),
            ..*look
        };
        picker_head(ui, &look, assets::t("composer.model"));
        let mut shown = 0;
        let selected = self
            .draft_target
            .and_then(|t| models.iter().find(|m| m.target.same_model(t)))
            .or_else(|| models.iter().find(|m| m.active));
        let mut caption = selected.and_then(|m| m.description.as_deref());
        ui.scroll().w_fill().max_h(260).gap(0).children(|ui| {
            for row in &models {
                let model = &row.target;
                let detail = row.description.as_deref().unwrap_or_else(|| {
                    if model.model.eq_ignore_ascii_case(&model.label) {
                        ""
                    } else {
                        &model.model
                    }
                });
                if !query.is_empty()
                    && !model.label.to_lowercase().contains(&query)
                    && !model.model.to_lowercase().contains(&query)
                    && !detail.to_lowercase().contains(&query)
                {
                    continue;
                }
                let response = self.model_row(ui, model, detail, mark, &look);
                if response.lit {
                    caption = Some(if detail.is_empty() {
                        &model.label
                    } else {
                        detail
                    });
                }
                if response.chosen {
                    action.picked = Some(
                        self.draft_target
                            .filter(|t| t.same_model(model))
                            .unwrap_or(model)
                            .clone(),
                    );
                    if row.settings.is_none()
                        && (model.agent_id == "dario"
                            || models.iter().any(|m| m.settings.is_some()))
                    {
                        if model.agent_id != "dario" {
                            action.prepare = Some(model.agent_id.clone());
                        }
                    } else if row.settings.as_ref().is_none_or(Vec::is_empty) {
                        ui.close_popover();
                    }
                }
                shown += 1;
            }
            if shown == 0 {
                ui.text(assets::t("find.noResults")).text_sm().muted();
            }
        });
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
            let mut target = self
                .draft_target
                .filter(|t| t.same_model(&row.target))
                .unwrap_or(&row.target)
                .clone();
            let mut options = settings.clone();
            for option in &mut options {
                if let Some(value) = target.inference.get(&option.id) {
                    option.current_value.clone_from(value);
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
                super::super::model::ModelMenu::settings(&parts, ui, &look, &options)
            {
                target.inference.insert(id, value);
                action.picked = Some(target);
            }
        }
        ui.separator();
        picker_foot(
            ui,
            &look,
            caption.unwrap_or(tr("选择后，下次发送时切换", "Switches on your next send")),
            width - 10.,
        );
    }

    fn model_row(
        &self,
        ui: &mut Ui<'_>,
        model: &Target,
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
        let choice = arco_proto::ConfigChoice {
            value: model.model.clone(),
            name: model.label.clone(),
            description: None,
            group: None,
            danger: false,
        };
        ui.key((&model.agent_id, &model.option_id, &model.model), |ui| {
            picker_row(ui, look, mark, &choice, PickerEntry::Model(detail), checked)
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
fn restore_mention(ui: &mut Ui<'_>, zh: bool) -> bool {
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    ui.separator();
    let undo = assets::icon_color_at(ui, "undo-2", false, ui.theme().muted_foreground, 14.);
    if ui
        .button(tr("撤销 @ 选择", "Restore @ mention"))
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
