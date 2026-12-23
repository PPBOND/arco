use super::*;
use crate::application::SuggestionsRequest;
#[path = "suggestions/choices.rs"]
mod choices;
#[path = "suggestions/popup.rs"]
mod popup;
struct Suggestions<'a> {
    input: &'a Response,
    owner: &'a Owner,
    trigger: &'a Trigger,
    agent_name: &'a str,
    zh: bool,
    model_query: bool,
    can_target: bool,
}

impl Conversation {
    pub(crate) fn completion_ui(&mut self, ui: &mut Ui<'_>, input: &Response, text: &str) {
        let owner = self.completion_owner();
        let next = self.completion_trigger(ui, input, text);
        let state = &mut self.product.completions;
        state.begin(&owner, next, input);
        let Some(trigger) = state
            .trigger
            .as_ref()
            .filter(|trigger| state.dismissed.as_ref() != Some(*trigger))
            .cloned()
        else {
            return;
        };
        let mut state = std::mem::take(state);
        if input.pasted() {
            state.pasted = Some(trigger.clone());
            state.dirty = true;
        }
        let model_query = !trigger.command
            && state.pasted.as_ref() != Some(&trigger)
            && !owner.cwd.is_empty()
            && state.context.outside_code(&text[..trigger.start]);
        let (can_target, use_native) =
            self.fetch_completions(ui, &mut state, &owner, &trigger, model_query);
        let zh = assets::language(&self.product.prefs).starts_with("zh");
        let agent_name = self
            .product
            .agents
            .iter()
            .find(|a| a.id == owner.agent)
            .map(|a| a.name.as_str())
            .unwrap_or(&owner.agent);
        let menu = Suggestions {
            input,
            trigger: &trigger,
            owner: &owner,
            zh,
            agent_name,
            model_query,
            can_target,
        };
        if state.dirty {
            self.rebuild_choices(&mut state, &menu, use_native);
        }
        let (picked, open, load_commands) = menu.show(ui, &mut state);
        if load_commands {
            self.load_completion_commands(ui, &mut state, &owner, can_target, input);
        }
        if !open {
            state.dismissed = Some(trigger.clone());
        }
        if let Some(at) = picked {
            self.accept_completion(ui, &mut state, &owner, trigger, (input, text), at);
        }

        self.product.completions = state;
    }

    fn completion_trigger(&self, ui: &Ui<'_>, input: &Response, text: &str) -> Option<Trigger> {
        let editable = self
            .product
            .thread
            .as_ref()
            .is_none_or(|thread| thread.resumable);
        if editable
            && ui.input().preedit.is_empty()
            && (input.focused() || self.product.completions.trigger.is_some())
        {
            ui.text_selection(input)
                .filter(|s| s.caret == s.anchor)
                .and_then(|selection| trigger(text, selection.caret))
        } else {
            None
        }
    }

    fn fetch_completions(
        &mut self,
        ui: &mut Ui<'_>,
        state: &mut State,
        owner: &Owner,
        trigger: &Trigger,
        model_query: bool,
    ) -> (bool, bool) {
        if model_query && state.epoch_models != Some(state.epoch) {
            state.epoch_models = Some(state.epoch);
            self.rpc(
                "conversations.targets",
                json!({"cwd":owner.cwd}),
                crate::application::Pending::Suggestions(SuggestionsRequest::Models(state.epoch)),
            );
        }
        let agy = arco_proto::harness_of(&owner.agent) == "antigravity";
        let can_target = (!agy || trigger.command)
            && self
                .product
                .agents
                .iter()
                .any(|agent| agent.id == owner.agent && agent.capabilities.mention_targets)
            && (!owner.cwd.is_empty() || agy);
        let changing = self.product.continuity.routes.get(self.draft_owner());
        let use_native = changing.is_none() && !self.product.commands.is_empty();
        if (trigger.command || can_target)
            && !state.fetching_commands
            && !state.targets_pending
            && state.commands.is_none()
            && !owner.agent.is_empty()
        {
            state.fetching_commands = true;
            let mut params = json!({"agentId":owner.agent,"cwd":owner.cwd});
            if let Some(route) = changing {
                params["selected"] = json!({(route.target.option_id.clone()):route.target.model});
            }
            self.rpc(
                "conversations.cachedCommands",
                params,
                crate::application::Pending::Suggestions(SuggestionsRequest::SlashCatalog(
                    state.epoch,
                )),
            );
        }
        if agy && trigger.command && can_target && !state.targets_pending && !state.targets_loaded {
            state.targets_pending = true;
            self.rpc(
                "agents.mentions",
                json!({"agentId":owner.agent,"cwd":owner.cwd}),
                crate::application::Pending::Suggestions(SuggestionsRequest::Completion {
                    epoch: state.epoch,
                    request: 0,
                    files: false,
                }),
            );
        }
        self.fetch_file_matches(ui, state, owner, trigger);
        (can_target, use_native)
    }
    fn fetch_file_matches(
        &mut self,
        ui: &mut Ui<'_>,
        state: &mut State,
        owner: &Owner,
        trigger: &Trigger,
    ) {
        if state.file_due.is_some_and(|due| Instant::now() >= due) && !state.files_pending {
            state.file_due = None;
            state.files_pending = true;
            self.rpc(
                "fs.find",
                json!({"cwd":owner.cwd,"query":trigger.query,"limit":30}),
                crate::application::Pending::Suggestions(SuggestionsRequest::Completion {
                    epoch: state.epoch,
                    request: state.request,
                    files: true,
                }),
            );
        }
        if let Some(due) = state.file_due {
            ui.request_repaint_after(due.saturating_duration_since(Instant::now()));
        }
    }

    fn load_completion_commands(
        &mut self,
        ui: &mut Ui<'_>,
        state: &mut State,
        owner: &Owner,
        can_target: bool,
        input: &Response,
    ) {
        state.error.clear();
        state.error_commands.clear();
        if can_target {
            state.targets_pending = true;
            self.rpc(
                "agents.mentions",
                json!({"agentId":owner.agent,"cwd":owner.cwd}),
                crate::application::Pending::Suggestions(SuggestionsRequest::Completion {
                    epoch: state.epoch,
                    request: 0,
                    files: false,
                }),
            );
        }
        let agy = arco_proto::harness_of(&owner.agent) == "antigravity";
        if !can_target || state.tab == 4 || (agy && state.tab == 0) {
            state.fetching_commands = true;
            let mut params = json!({"agentId":owner.agent,"cwd":owner.cwd,"prepare":true});
            if let Some(route) = self.product.continuity.routes.get(self.draft_owner()) {
                params["selected"] = json!({(route.target.option_id.clone()):route.target.model});
            }
            self.rpc(
                "agents.options",
                params,
                crate::application::Pending::Suggestions(SuggestionsRequest::SlashCatalog(
                    state.epoch,
                )),
            );
        }
        ui.focus(input);
    }

    fn accept_completion(
        &mut self,
        ui: &mut Ui<'_>,
        state: &mut State,
        owner: &Owner,
        trigger: Trigger,
        (input, text): (&Response, &str),
        at: usize,
    ) {
        let Some(choice) = state.choices.get(at) else {
            return;
        };
        if let Entry::Load(id) = &choice.kind {
            self.rpc(
                "agents.options",
                json!({"agentId":id,"cwd":owner.cwd,"prepare":true}),
                crate::application::Pending::Suggestions(SuggestionsRequest::LoadTargets(
                    state.epoch,
                )),
            );
            ui.focus(input);
        } else {
            if let Entry::Model(target) = &choice.kind {
                if self.selected.is_empty() && self.product.agent != target.agent_id {
                    self.select_new_agent(target.agent_id.clone());
                }
                let mut selection = Selection::new(
                    target.clone(),
                    trigger.start,
                    text[trigger.start..trigger.end].to_owned(),
                );
                selection.update_access_mode(
                    state.models.as_deref().unwrap_or_default(),
                    self.product.thread.as_ref(),
                    &self.product.options,
                );
                self.product
                    .continuity
                    .routes
                    .insert(owner.thread.clone(), selection);
            }
            ui.replace_text(input, trigger.start..trigger.end, &choice.insert);
            ui.focus(input);
            if let Entry::File(path) = &choice.kind {
                self.product
                    .composer
                    .mentioned
                    .entry(owner.thread.clone())
                    .or_default()
                    .insert(path.clone());
            }
            self.mark_draft(&owner.thread);
            state.dismissed = Some(trigger);
            state.trigger = None;
        }
    }
}

impl State {
    fn begin(&mut self, owner: &std::rc::Rc<Owner>, next: Option<Trigger>, input: &Response) {
        if !self
            .owner
            .as_ref()
            .is_some_and(|previous| std::rc::Rc::ptr_eq(previous, owner))
        {
            let epoch = self.epoch + 1;
            *self = State {
                epoch,
                owner: Some(owner.clone()),
                ..Default::default()
            };
        }
        if self.trigger.is_none()
            && next.is_some()
            && self
                .targets_at
                .is_some_and(|at| at.elapsed() > Duration::from_secs(30))
        {
            self.targets_loaded = false;
        }
        if self.trigger != next {
            if next.is_none() {
                self.context = MentionContext::default();
            }
            if self.trigger.as_ref().map(|t| t.command) != next.as_ref().map(|t| t.command) {
                self.tab = 0;
                if self.commands.is_some()
                    && self
                        .targets_at
                        .is_none_or(|at| at.elapsed() > Duration::from_secs(30))
                {
                    self.commands = None;
                }
            }
            self.trigger = next;
            self.dismissed = None;
            self.active = 0;
            self.dirty = true;
            self.reveal = true;
            self.accept = false;
            self.files_pending = false;
            self.request += 1;
            self.file_due = self
                .trigger
                .as_ref()
                .filter(|t| !t.command && !owner.cwd.is_empty())
                .map(|_| Instant::now() + Duration::from_millis(45));
        }

        self.input = Some(*input);
    }
}
