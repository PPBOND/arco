use super::{Conversation, Pending, Ui, assets, json};

impl Conversation {
    pub(crate) fn main_turn_running(&self) -> bool {
        self.product.thread.as_ref().is_some_and(|thread| {
            thread.id == self.selected
                && (thread.status == arco_proto::ThreadStatus::Running
                    || (thread.status == arco_proto::ThreadStatus::AwaitingInput
                        && !self.timeline.requests.is_empty()))
                && self.timeline.requests.values().all(|r| {
                    r.resolution.is_some()
                        || r.request_id.starts_with(arco_agent_api::SUGGESTED_REPLY)
                        || r.request_id
                            .starts_with(arco_agent_api::CODEX_ASYNC_QUESTION)
                })
        })
    }

    pub(crate) fn can_steer(&self) -> bool {
        self.main_turn_running()
            && self
                .composer_agent()
                .is_some_and(|agent| agent.capabilities.mid_turn_input)
    }
    pub(crate) fn can_stop_and_send(&self) -> bool {
        self.main_turn_running()
            && self.timeline.requests.is_empty()
            && self
                .composer_agent()
                .is_some_and(|agent| !agent.capabilities.mid_turn_input)
    }
    pub(crate) fn default_send_mode(&self) -> &'static str {
        if self.can_steer() && self.product.prefs["runningSendMode"] != "queue" {
            "steer"
        } else {
            "queue"
        }
    }

    pub(crate) fn new_view(&mut self, ui: &mut Ui<'_>) {
        let width = ui.available_width();
        let inset = self.column_margin(width);
        ui.column()
            .fill()
            .justify_center()
            .pb(16)
            .gap(12)
            .children(|ui| {
                self.new_title(ui, inset);
                self.no_agent_hint(ui, inset);
                self.sign_in_hint(ui, inset);
                self.model_warning(ui, inset);
                self.composer(ui, inset);
            });
    }

    fn new_title(&self, ui: &mut Ui<'_>, inset: f32) {
        if let Some(parent) = self.product.new_parent() {
            let title = self
                .product
                .catalogue
                .ids
                .get(parent)
                .and_then(|i| self.catalog.get(*i))
                .map_or(parent, |t| t.title.as_str());
            ui.column()
                .w_fill()
                .px(inset)
                .gap(6)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t("thread.newChild"))
                        .text_size(24.)
                        .font_semibold();
                    ui.text(title).truncate();
                    ui.text(assets::t("thread.childHint"))
                        .text_size(12.)
                        .muted();
                });
            return;
        }
        let project = self
            .product
            .catalogue
            .projects
            .iter()
            .find(|project| project.path == self.product.cwd)
            .filter(|_| !self.product.cwd.is_empty());
        let exists = project.map(|project| project.exists);
        let title = project
            .map(|project| project.name.as_str())
            .unwrap_or_else(|| assets::t("new.title"));
        // The original's `mb-6` under the heading, with the 12-pixel gap.
        let row = ui.row().w_fill().px(inset).pb(12).gap(10);
        row.justify_center().items_center().children(|ui| {
            match exists {
                Some(true) => assets::project_folder(ui, 28.),
                Some(false) => {
                    let muted = ui.theme().muted_foreground.alpha(0.7);
                    let icon = assets::icon_color_at(ui, "folder-x", false, muted, 28.);
                    ui.image(&icon).size(28, 28);
                }
                None => {}
            }
            ui.text(title).text_size(30.).truncate();
        });
    }

    fn no_agent_hint(&mut self, ui: &mut Ui<'_>, inset: f32) {
        if self.product.usable_agents().next().is_none() {
            let loading = self
                .product
                .pending
                .values()
                .any(|pending| matches!(pending, Pending::Data("agents", ..)));
            ui.row()
                .w_fill()
                .px(inset)
                .gap(8)
                .items_center()
                .children(|ui| {
                    ui.text(assets::t(if loading {
                        "composer.detectingAgents"
                    } else {
                        "composer.noAgentsFound"
                    }))
                    .text_sm()
                    .muted()
                    .w_fill();
                    if ui
                        .button(assets::t("common.retry"))
                        .small()
                        .ghost()
                        .disabled(loading || !self.product.connected)
                        .clicked()
                    {
                        self.fetch("agents.list", json!({}), "agents");
                    }
                });
        }
    }

    fn sign_in_hint(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let mut selected = None;
        if let Some(agent) = self.product.agents.iter().find(|agent| {
            agent.id == self.product.agent && agent.auth.state == arco_proto::AuthState::Required
        }) {
            ui.column().w_fill().px(inset).children(|ui| {
                let warning = ui.theme().warning;
                ui.column()
                    .w_fill()
                    .p(12)
                    .gap(8)
                    .rounded(12)
                    .border(1, warning.alpha(0.4))
                    .children(|ui| {
                        ui.text(assets::t("composer.needsSignIn")).font_medium();
                        ui.text(assets::t("composer.signInHint").replace("{agent}", &agent.name))
                            .text_sm()
                            .muted()
                            .w_fill();
                        ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                            for method in &agent.auth.methods {
                                if ui
                                    .button(&method.name)
                                    .small()
                                    .disabled(!self.product.connected)
                                    .clicked()
                                {
                                    selected =
                                        Some(json!({"agentId":agent.id,"methodId":method.id}));
                                }
                            }
                        });
                    });
            });
        }
        if let Some(params) = selected {
            self.action("agents.authenticate", params);
        }
    }

    fn model_warning(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let option_error = self.product.new_options.failure().map(str::to_owned);
        if self.product.new_options.unavailable() || option_error.is_some() {
            ui.column().w_fill().px(inset).gap(6).children(|ui| {
                ui.text(
                    option_error
                        .as_deref()
                        .unwrap_or(assets::t("composer.modelUnavailable")),
                )
                .text_sm()
                .muted()
                .w_fill();
                ui.row().w_fill().gap(6).flex_wrap().children(|ui| {
                    if ui
                        .button(assets::t("composer.useDefaultModel"))
                        .small()
                        .ghost()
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
                    if ui
                        .button(assets::t(if option_error.is_some() {
                            "common.retry"
                        } else {
                            "composer.loadOptions"
                        }))
                        .small()
                        .ghost()
                        .clicked()
                    {
                        self.load_options(true);
                    }
                });
            });
        }
    }
    pub(crate) fn read_only_thread(&self) -> Option<&arco_proto::ThreadSummary> {
        self.product.thread.as_ref().filter(|thread| {
            !self.selected.is_empty()
                && thread.id == self.selected
                && !thread.live
                && !thread.resumable
        })
    }

    pub(super) fn read_only_footer(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let Some(thread) = self.read_only_thread() else {
            return;
        };
        let name = self
            .composer_agent()
            .map_or(thread.agent_id.as_str(), |agent| &agent.name);
        let hint = assets::t("thread.readOnlyHint").replace("{agent}", name);
        let project = self.header_place().and_then(|(_, name)| name);
        let label = project
            .as_ref()
            .map(|name| assets::t("sidebar.newThreadIn").replace("{name}", name))
            .unwrap_or_else(|| assets::t("sidebar.newThread").to_owned());
        let theme = ui.theme();
        let width = (ui.available_width() - 2. * inset - 32.).max(80.);
        let lock = assets::icon_color_at(ui, "lock", false, theme.muted_foreground, 16.);
        let mut start = false;
        ui.column().w_fill().px(inset).pb(16).children(|ui| {
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .rounded(12)
                .bg(theme.muted)
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.image(&lock).size(16, 16);
                        ui.text(assets::t("composer.readOnly")).font_medium();
                    });
                    ui.text(&hint).text_sm().muted().w_fill();
                    let natural = ui
                        .font_system()
                        .measure(cpui::Font::ui(theme.font_size_sm), &label)
                        .ceil()
                        + 2.5 * theme.spacing
                        + 2.;
                    let button = ui
                        .button(&label)
                        .small()
                        .outline()
                        .w(natural.min(width))
                        .truncate();
                    start = if natural > width {
                        button.tooltip(&label).clicked()
                    } else {
                        button.clicked()
                    };
                });
        });
        if start {
            self.start_editable_thread(
                thread.agent_id.clone(),
                thread.cwd.clone().unwrap_or_default(),
            )
        }
    }

    fn start_editable_thread(&mut self, agent: String, cwd: String) {
        if self
            .product
            .usable_agents()
            .any(|candidate| candidate.id == agent)
        {
            self.product.agent = agent;
        }
        self.new_thread(Some(cwd));
    }

    pub(crate) fn composer_enabled(&self) -> bool {
        let owner = self.draft_owner();
        let sending = self.product.pending_sends.contains(owner)
            || self.product.recovery.contains_key(owner)
            || self.product.continuity.routes.get(owner)
                .and_then(|route| route.preview.as_ref())
                .is_some_and(|(_, preview)| preview.tokens > preview.available)
            || self.product.pending.values().any(|pending| {
                matches!(pending, Pending::Attachment { thread, .. } | Pending::RoutePreview(thread, ..)
                    if thread == owner)
            });
        let target_can_send = if self.selected.is_empty() {
            !self.product.new_options.loading() && self.new_agent_can_send()
        } else {
            self.product
                .thread
                .as_ref()
                .is_some_and(|thread| thread.resumable || thread.live)
        };
        self.product.connected
            && !self.opening
            && !(self.selected.is_empty() && self.product.worktrees.draft.creating)
            && !self.drafts_send_blocked(owner)
            && !sending
            && target_can_send
            && (!self.selected.is_empty() || self.product.new_thread_open)
    }
}
