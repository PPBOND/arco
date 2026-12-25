use super::{BTreeMap, Conversation, HashSet, ThreadSummary, assets, json};

impl Conversation {
    pub(crate) fn upsert(&mut self, threads: Vec<ThreadSummary>) {
        self.product.catalogue.clock += 1;
        for thread in &threads {
            self.product
                .catalogue
                .changes
                .insert(thread.id.clone(), self.product.catalogue.clock);
        }
        self.merge_summaries(threads);
    }
    pub(crate) fn merge_summaries(&mut self, threads: Vec<ThreadSummary>) {
        if let Some(core) = self.core.upgrade() {
            let logical = &mut self.product.continuity.logical;
            let ids = threads
                .iter()
                .filter(|t| {
                    t.parent.is_none()
                        && !logical.by_id.contains_key(&t.id)
                        && core.may_be_managed(&t.id)
                        && logical.requested.insert(t.id.clone())
                })
                .map(|t| t.id.clone())
                .collect();
            self.request_bindings(ids);
        }
        let single = threads.len() == 1;
        for thread in threads {
            if let Some(link) = thread.parent.as_ref().filter(|p| p.delegated) {
                let delegated = &mut self.product.catalogue.delegated;
                let children = delegated.entry(link.thread_id.clone()).or_default();
                if !children.contains(&thread.id) {
                    children.push(thread.id.clone());
                }
            }
            if thread.archived || !crate::child::keeps_unread(&thread) {
                self.clear_unread(&thread.id);
            }
            self.product.notices.observe(&thread, &self.product.prefs);
            if thread.id == self.selected {
                self.product.tools.raw.dirty |= self
                    .product
                    .thread
                    .as_ref()
                    .is_none_or(|before| before.status != thread.status);
                self.product.thread = Some(thread.clone());
            }
            for pane in self.split.others_mut() {
                if pane.selected == thread.id {
                    let before = pane.product.thread.replace(thread.clone());
                    pane.product.tools.raw.dirty |=
                        before.is_none_or(|before| before.status != thread.status);
                }
            }
            if let Some(&at) = self.product.catalogue.ids.get(&thread.id) {
                let before = &self.catalog[at];
                if before == &thread {
                    continue;
                }
                if !self.product.sidebar.dirty {
                    if single && crate::sidebar::model::same_placement(before, &thread) {
                        // Update every visible copy, including pinned and attention rows.
                        for row in &mut self.product.sidebar.rows {
                            if let crate::sidebar::Row::Thread(summary, ..) = row
                                && summary.id == thread.id
                            {
                                summary.as_mut().clone_from(&thread);
                            }
                        }
                    } else {
                        self.product.sidebar.dirty = true;
                    }
                }
                self.catalog[at] = thread;
            } else {
                self.product.sidebar.dirty = true;
                self.product
                    .catalogue
                    .ids
                    .insert(thread.id.clone(), self.catalog.len());
                self.catalog.push(thread);
            }
        }
    }
    pub(crate) fn remove_threads(&mut self, ids: Vec<String>) {
        self.product.catalogue.clock += 1;
        for id in &ids {
            self.recent.remove(id);
            self.clear_unread(id);
            self.product.notices.remove(id);
            self.product
                .catalogue
                .changes
                .insert(id.clone(), self.product.catalogue.clock);
            self.product
                .catalogue
                .pages
                .remove(&crate::catalogue::Scope::Children(id.clone()));
        }
        let removed: HashSet<_> = ids.into_iter().collect();
        self.close_removed(&removed);
        self.product.catalogue.delegated.retain(|parent, children| {
            children.retain(|child| !removed.contains(child));
            !removed.contains(parent) && !children.is_empty()
        });
        if removed.contains(&self.child.id)
            || self
                .child
                .list
                .as_ref()
                .is_some_and(|id| removed.contains(id))
        {
            self.close_child();
        }
        self.catalog.retain(|thread| !removed.contains(&thread.id));
        self.product.catalogue.ids = self
            .catalog
            .iter()
            .enumerate()
            .map(|(at, thread)| (thread.id.clone(), at))
            .collect();
        if removed.contains(&self.selected) {
            self.snapshot_ready = false;
            self.new_thread(None);
            self.product.new_thread_open = false;
        }
        self.close_background_chats(Some(&removed));
        self.product.side_questions.forget(&removed);
        self.product.sidebar.dirty = true;
        self.sync_subscriptions();
    }
    pub(crate) fn new_thread(&mut self, cwd: Option<String>) {
        self.open_composer(cwd, String::new());
    }

    pub(crate) fn new_child(&mut self, parent: &str, cwd: String) {
        let source = self.product.thread.as_ref().filter(|thread| {
            thread.id == parent
                && self.selected == parent
                && thread.live
                && thread.cwd.as_ref() == Some(&cwd)
                && self.snapshot_ready
        });
        let access = source.map(|thread| {
            let values = self
                .product
                .options
                .iter()
                .filter(|o| {
                    arco_agent_api::is_access_option(o)
                        && !self
                            .product
                            .option_edits
                            .contains_key(&(parent.to_owned(), o.id.clone()))
                })
                .map(|o| (o.id.clone(), o.current_value.clone()))
                .collect();
            (thread.agent_id.clone(), values)
        });
        // Native thread IDs always have a nonempty agent before the first colon.
        self.open_composer(Some(cwd), format!(":child:{parent}"));
        if let Some((agent, values)) = access
            && self.product.agent == agent
        {
            self.product.new_options.parent_access = values;
        }
    }

    pub(crate) fn draft_owner(&self) -> &str {
        if self.selected.is_empty() {
            &self.product.new_draft_key
        } else {
            &self.selected
        }
    }

    fn open_composer(&mut self, cwd: Option<String>, key: String) {
        self.go_to_blank(&key);
        self.product.leave_child_draft();
        if !key.is_empty() {
            self.product.ordinary_agent = Some(self.product.agent.clone());
            if let Some(thread) = &self.product.thread
                && key.strip_prefix(":child:") == Some(thread.id.as_str())
            {
                self.product.agent.clone_from(&thread.agent_id);
            }
        }
        self.product.new_draft_key = key;
        self.restoring_thread = false;
        self.retain_current_session();
        self.cancel_main_history();
        self.close_child();
        self.park_side_chat();
        self.workspace.open = false;
        #[cfg(windows)]
        self.cancel_voice();
        self.generation += 1;
        self.product.tools.raw.clear();
        self.product.new_thread_open = true;
        self.product.composer.request_focus = true;
        self.selected.clear();
        self.clear_session_snapshot();
        self.product.thread = None;
        self.product.replace_options(Vec::new());
        self.product.commands.clear();
        self.product.queue.clear();
        self.product.usage = Default::default();
        self.product.new_options = Default::default();
        if let Some(route) = self
            .product
            .continuity
            .routes
            .get(&self.product.new_draft_key)
        {
            self.product.agent.clone_from(&route.target.agent_id);
        } else if let Some((agent, _)) = self
            .product
            .composer
            .drafts
            .child_models
            .get(&self.product.new_draft_key)
        {
            self.product.agent.clone_from(agent);
        }
        self.opening = false;
        self.open_error = None;
        if self.product.connected {
            self.status.clear();
        }
        self.product.settings_page = None;
        self.product.workflows.page = None;
        self.sync_subscriptions();
        if let Some(cwd) = cwd {
            if crate::sidebar::path_key(&cwd) != crate::sidebar::path_key(&self.product.cwd) {
                self.product.worktrees.draft.project_changed();
            }
            self.product.cwd = cwd;
        }
        // Branches and worktrees may have changed outside since the project was last asked.
        let cwd = self.product.cwd.clone();
        if !cwd.is_empty() {
            self.request_worktrees(&cwd);
        }
        self.load_options(false);
    }
    pub(crate) fn use_default_model(&mut self) {
        self.product.new_options.use_default();
        if self.product.new_parent().is_some() {
            self.product.new_options.child_model = None;
            let key = self.product.new_draft_key.clone();
            self.product
                .composer
                .drafts
                .child_models
                .insert(key.clone(), (self.product.agent.clone(), None));
            self.mark_draft(&key);
        }
    }
    pub(crate) fn load_options(&mut self, prepare: bool) {
        let agent = self
            .product
            .thread
            .as_ref()
            .map(|t| t.agent_id.clone())
            .unwrap_or_else(|| self.product.agent.clone());
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.clone())
            .unwrap_or_else(|| self.product.cwd.clone());
        if !agent.is_empty() {
            if self.selected.is_empty() {
                let option_error = self.product.new_options.failure().map(str::to_owned);
                let version = self
                    .product
                    .agents
                    .iter()
                    .find(|entry| entry.id == agent)
                    .and_then(|entry| entry.version.as_deref());
                let changed = self.product.new_options.begin(
                    &agent,
                    &cwd,
                    version,
                    self.product.prefs["bypassMemoryScope"] == "global",
                );
                if changed {
                    self.product.new_options.child_model = self
                        .product
                        .composer
                        .drafts
                        .child_models
                        .get(&self.product.new_draft_key)
                        .filter(|(owner, _)| *owner == agent)
                        .and_then(|(_, model)| model.clone());
                    self.product.replace_options(Vec::new());
                }
                if prepare {
                    if !self.product.new_options.loading_model() {
                        self.product.preload = Default::default();
                    }
                    self.product.new_options.prepare();
                } else if let Some(cached) = self.product.new_options.cached_model() {
                    *self.product.revisions.entry("options").or_default() += 1;
                    self.install_options(cached);
                    return;
                }
                if (changed || prepare)
                    && (option_error.as_ref() == Some(&self.status)
                        || self.status
                            == assets::text(&self.product.prefs, "composer.modelUnavailable"))
                {
                    self.status.clear();
                }
            }
            let selected = if self.selected.is_empty() {
                self.product
                    .new_options
                    .model_request(&self.product.options)
            } else if let Some(model) = self.product.thread.as_ref().and_then(|t| t.model.as_ref())
                && (arco_proto::harness_of(&agent) == "claude"
                    || arco_proto::harness_of(&agent) == "antigravity"
                    || self
                        .product
                        .agents
                        .iter()
                        .any(|info| info.id == agent && info.kind == arco_proto::AgentKind::Codex))
                && !model.is_empty()
            {
                BTreeMap::from([("model".into(), model.clone())])
            } else {
                BTreeMap::new()
            };
            if self.selected.is_empty() && !prepare && self.use_preload(&agent, &cwd, &selected) {
                return;
            }
            let mut params =
                json!({"agentId":agent,"cwd":cwd,"selected":selected,"prepare":prepare});
            if !self.selected.is_empty() {
                params["threadId"] = json!(self.selected);
            }
            self.fetch("agents.options", params, "options");
        }
    }
}
