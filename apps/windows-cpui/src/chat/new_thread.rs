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

    /// A child at work in its parent's session, which passes on what the user says and a Stop.
    pub(crate) fn guided_child(&self) -> bool {
        self.product.thread.as_ref().is_some_and(|thread| {
            thread.parent_led
                && thread.id == self.selected
                && crate::work_projection::running(Some(thread))
        })
    }

    pub(crate) fn can_steer(&self) -> bool {
        self.guided_child()
            || self.main_turn_running()
                && self
                    .product
                    .thread
                    .as_ref()
                    .is_some_and(|t| t.resumable && t.can_accept_direct_input.unwrap_or(t.live))
                && self
                    .composer_agent()
                    .is_some_and(|agent| agent.capabilities.mid_turn_input)
    }
    /// Whether queued messages wait for the user and not for the end of a turn, as after a stop.
    pub(crate) fn queue_waits(&self) -> bool {
        self.product.thread.as_ref().is_some_and(|thread| {
            thread.id == self.selected
                && thread.resumable
                && matches!(
                    thread.status,
                    arco_proto::ThreadStatus::Idle | arco_proto::ThreadStatus::Error
                )
        })
    }
    pub(crate) fn can_stop_and_send(&self) -> bool {
        self.main_turn_running()
            && self
                .product
                .thread
                .as_ref()
                .is_some_and(|t| t.live && t.resumable)
            && self.timeline.requests.is_empty()
            && self
                .composer_agent()
                .is_some_and(|agent| !agent.capabilities.mid_turn_input)
    }
    pub(crate) fn default_send_mode(&self) -> &'static str {
        // There is no later turn that a message for such a child could wait for.
        if self.guided_child() {
            "steer"
        } else {
            self.running_send_mode(self.can_steer(), false)
        }
    }

    pub(crate) fn running_send_mode(&self, can_steer: bool, alternate: bool) -> &'static str {
        if can_steer && ((self.product.prefs["runningSendMode"] != "queue") != alternate) {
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
                if self.workflow_entry_available() && self.workflow_launch(ui, inset) {
                    return;
                }
                self.no_agent_hint(ui, inset);
                self.sign_in_hint(ui, inset);
                self.model_warning(ui, inset);
                self.composer(ui, inset);
                if self.product.composer.starting.is_some() {
                    ui.request_repaint();
                }
            });
    }

    pub(crate) fn workflow_entry_available(&mut self) -> bool {
        if self.selected.is_empty() {
            self.product.new_thread_open
                && self.product.new_parent().is_none()
                && !self.creating_worktree()
        } else {
            self.product
                .thread
                .as_ref()
                .is_some_and(|t| t.id == self.selected && t.resumable)
                && !self.guided_child()
                && !self.workflows_open()
        }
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
        let project = if self.product.cwd.is_empty() {
            None
        } else {
            self.project_by_key(&crate::sidebar::path_key(&self.product.cwd))
        };
        let exists = project.map(|project| project.exists);
        let title = project.map_or_else(
            || assets::t("new.ask").to_owned(),
            |project| assets::t("new.askIn").replace("{project}", &project.name),
        );
        let row = ui.row().w_fill().px(inset).gap(10);
        row.justify_center().items_center().children(|ui| {
            // The tray below the message names the project's folder, except one that is gone.
            if exists == Some(false) {
                let muted = ui.theme().muted_foreground.alpha(0.7);
                let icon = assets::icon_color_at(ui, "folder-x", false, muted, 26.);
                ui.image(&icon).size(26, 26);
            }
            ui.text(&title).text_size(26.).font_semibold().truncate();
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
        let chosen = self.product.agents.iter().find(|agent| {
            agent.id == self.product.agent && agent.auth.state == arco_proto::AuthState::Required
        });
        let Some(agent) = chosen.cloned() else { return };
        let warning = ui.theme().warning;
        ui.column().w_fill().px(inset).children(|ui| {
            ui.column()
                .w_fill()
                .p(14)
                .gap(8)
                .rounded(12)
                .border(1, warning.alpha(0.4))
                .children(|ui| self.sign_in_card(ui, &agent));
        });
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
                && !self.guided_child()
        })
    }

    /// Stands where a child of the agent's own would take messages if its parent did not alone
    /// give it work: where to ask for more, and how to go on without the parent.
    fn child_footer(&mut self, ui: &mut Ui<'_>, inset: f32, parent: &str) {
        let Some(thread) = self.product.thread.as_ref() else {
            return;
        };
        let (id, led) = (thread.id.clone(), thread.parent_led);
        let copies = self
            .composer_agent()
            .is_some_and(|agent| agent.capabilities.fork.whole);
        let theme = ui.theme();
        let icon = if led { "corner-down-left" } else { "lock" };
        let icon = assets::icon_color_at(ui, icon, false, theme.muted_foreground, 16.);
        let title = assets::t(if led {
            "child.done"
        } else {
            "composer.readOnly"
        });
        let (mut open, mut copy) = (false, false);
        ui.column().w_fill().px(inset).pb(16).children(|ui| {
            ui.column()
                .w_fill()
                .p(14)
                .gap(10)
                .rounded(12)
                .bg(theme.muted)
                .children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.image(&icon).size(16, 16);
                        ui.text(title).font_medium();
                    });
                    ui.text(assets::t("child.doneHint"))
                        .text_sm()
                        .muted()
                        .w_fill();
                    ui.row().w_fill().gap(8).flex_wrap().children(|ui| {
                        open = ui
                            .button(assets::t("thread.openParent"))
                            .small()
                            .outline()
                            .clicked();
                        copy = copies
                            && ui
                                .button(assets::t("child.copy"))
                                .small()
                                .outline()
                                .disabled(!self.product.connected)
                                .clicked();
                    });
                });
        });
        if open {
            self.open(parent.to_owned());
        } else if copy {
            self.action("threads.fork", json!({"threadId": id}));
        }
    }

    pub(super) fn read_only_footer(&mut self, ui: &mut Ui<'_>, inset: f32) {
        let Some(thread) = self.read_only_thread() else {
            return;
        };
        if arco_proto::harness_of(&thread.agent_id) == "codex"
            && thread.parent.as_ref().is_some_and(|link| !link.delegated)
            && let Some(parent) = crate::child::parent_session(thread).map(str::to_owned)
        {
            return self.child_footer(ui, inset, &parent);
        }
        let name = self
            .composer_agent()
            .map_or(thread.agent_id.as_str(), |agent| &agent.name);
        let parent = thread
            .parent
            .as_ref()
            .filter(|_| {
                arco_proto::harness_of(&thread.agent_id) == "antigravity"
                    && thread.source == arco_proto::ThreadSource::Exec
            })
            .and_then(|link| self.product.catalogue.ids.get(&link.thread_id))
            .and_then(|i| self.catalog.get(*i))
            .and_then(|p| Some((p.id.clone(), p.cwd.clone()?)));
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let hint = if parent.is_some() {
            if zh {
                "这是 AGY 命令行的一次性记录。可在主会话的项目中新建可继续对话的子会话。"
            } else {
                "This AGY command ran once. Start an interactive child in the parent project."
            }
            .to_owned()
        } else {
            assets::t("thread.readOnlyHint").replace("{agent}", name)
        };
        let project = self.header_place().and_then(|(_, name)| name);
        let label = if parent.is_some() {
            if zh {
                "新建 AGY 子会话"
            } else {
                "New AGY child"
            }
            .to_owned()
        } else {
            project
                .as_ref()
                .map(|name| assets::t("sidebar.newThreadIn").replace("{name}", name))
                .unwrap_or_else(|| assets::t("sidebar.newThread").to_owned())
        };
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
                    if thread.can_accept_direct_input.is_some() {
                        ui.row().gap(6).children(|ui| {
                            if let Some(key) = match thread.status {
                                arco_proto::ThreadStatus::Running => Some("status.running"),
                                arco_proto::ThreadStatus::Idle => None,
                                arco_proto::ThreadStatus::Error => Some("status.error"),
                                arco_proto::ThreadStatus::AwaitingInput => {
                                    Some("status.awaiting_input")
                                }
                            } {
                                ui.text(assets::t(key)).text_sm();
                            }
                            for o in self.product.options.iter().filter(|o| {
                                matches!(
                                    o.category,
                                    arco_proto::ConfigCategory::Model
                                        | arco_proto::ConfigCategory::ThoughtLevel
                                ) && !o.current_value.is_empty()
                            }) {
                                ui.text(super::composer_style::label(o))
                                    .text_sm()
                                    .truncate();
                            }
                        });
                    }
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
            if let Some((id, cwd)) = parent {
                let agent = thread.agent_id.clone();
                if !self.product.usable_agents().any(|a| a.id == agent) {
                    self.report(assets::t("composer.unavailable").to_owned());
                    return;
                }
                self.new_child(&id, cwd);
                if self
                    .drafts
                    .get(self.draft_owner())
                    .is_none_or(String::is_empty)
                    && self.product.agent != agent
                {
                    self.select_new_agent(agent);
                }
                return;
            }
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
            || (self.native_dario_selection(owner) && self.product.option_edits.keys().any(|(id,_)| id == owner))
            || self.product.recovery.contains_key(owner)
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
                || self.guided_child()
        };
        self.product.connected
            && !self.opening
            && !(self.selected.is_empty() && self.product.worktrees.draft.creating.is_some())
            && !self.drafts_send_blocked(owner)
            && !sending
            && target_can_send
            && (!self.selected.is_empty() || self.product.new_thread_open)
    }
}
