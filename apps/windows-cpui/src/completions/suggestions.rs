use super::*;
use crate::application::SuggestionsRequest;
#[path = "suggestions/choices.rs"]
mod choices;
#[path = "suggestions/popup.rs"]
pub(super) mod popup;
#[path = "suggestions/teams.rs"]
mod teams;
pub(super) use teams::Teams;
struct Suggestions<'a> {
    input: &'a Response,
    owner: &'a Owner,
    trigger: &'a Trigger,
    agent_name: &'a str,
    zh: bool,
    can_target: bool,
}

/// What the user did in the menu.
#[derive(Default)]
struct Shown {
    picked: Option<usize>,
    closed: bool,
    load_commands: bool,
    allow_calls: bool,
}

impl Conversation {
    pub(crate) fn completion_ui(&mut self, ui: &mut Ui<'_>, input: &Response, text: &mut String) {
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
            state.pasted = true;
            state.dirty = true;
        }
        // Pasted text and code can have an @ that calls nobody.
        let mention =
            !trigger.command && !state.pasted && state.context.outside_code(&text[..trigger.start]);
        let calls = if mention { self.calls() } else { Calls::Never };
        if state.calls != calls {
            state.calls = calls;
            state.dirty = true;
        }
        if trigger.call.is_some() {
            self.call_ui(ui, &mut state, &owner, trigger, input);
            self.product.completions = state;
            return;
        }
        let existing = !self.selected.is_empty() && !self.product.new_thread_open;
        let workflows = !state.pasted
            && (trigger.command || mention && (existing || !trigger.query.is_empty()))
            && self.workflow_entry_available();
        if workflows != state.workflows {
            state.workflows = workflows;
            state.dirty = true;
        }
        if state.tab == 1 && calls == Calls::Never
            || state.tab == TEAM_TAB && !(workflows && existing)
        {
            state.tab = 0;
            state.dirty = true;
        }
        if workflows && matches!(state.tab, 0 | 4 | TEAM_TAB) {
            self.load_workflow_choices();
        }
        let (can_target, use_native) = self.fetch_completions(ui, &mut state, &owner, &trigger);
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
            can_target,
        };
        if state.dirty {
            self.rebuild_choices(&mut state, &menu, use_native);
        }
        let shown = menu.show(ui, &mut state);
        if shown.load_commands {
            self.load_completion_commands(ui, &mut state, &owner, can_target, input);
        }
        if shown.allow_calls {
            self.change_option(arco_proto::CHILD_SESSIONS_OPTION, "enabled");
            ui.focus(input);
        }
        if shown.closed {
            state.dismissed = Some(trigger.clone());
        }
        if let Some(at) = shown.picked {
            if let Some(choice) = state.choices.get(at)
                && let Some((id, specialist)) = choice.kind.launch()
            {
                if self.choose_team_role(id, specialist) {
                    if matches!(choice.kind, Entry::Team(..)) {
                        state.teams.remember(&choice.kind);
                    }
                    // The composer disappears on the next frame, so a deferred
                    // editor replacement would leave the trigger in its draft.
                    text.replace_range(trigger.start..trigger.end, "");
                    self.mark_draft(&owner.thread);
                    state.trigger = None;
                    state.accept = false;
                    ui.request_repaint();
                }
            } else {
                self.accept_completion(ui, &mut state, &owner, trigger, input, at);
            }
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
                .and_then(|selection| {
                    let at = selection.caret;
                    trigger(text, at).or_else(|| self.call_before(text, at))
                })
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
    ) -> (bool, bool) {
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
            state.error_commands.clear();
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
        if state.tab != TEAM_TAB {
            self.fetch_file_matches(ui, state, owner, trigger);
        }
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
        input: &Response,
        at: usize,
    ) {
        let Some(choice) = state.choices.get(at) else {
            return;
        };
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

impl State {
    pub(crate) fn workflow_choices_changed(&mut self) {
        self.teams.invalidate();
        if self.trigger.is_some() {
            self.dirty = true;
        }
    }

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
            if self.trigger.as_ref().map(|t| t.start) != next.as_ref().map(|t| t.start) {
                self.teams.invalidate();
            }
            if next.is_none() {
                self.context = MentionContext::default();
            }
            let kind = |t: &Trigger| (t.command, t.call.is_some());
            if self.trigger.as_ref().map(kind) != next.as_ref().map(kind) {
                self.tab = 0;
                if self.commands.is_some()
                    && self
                        .targets_at
                        .is_none_or(|at| at.elapsed() > Duration::from_secs(30))
                {
                    self.commands = None;
                }
            }
            fn agent(trigger: &Trigger) -> Option<(usize, &str)> {
                Some((trigger.start, &trigger.call.as_ref()?.agent))
            }
            let call = next.as_ref().and_then(|trigger| trigger.call.as_ref());
            let same = call.is_some()
                && next.as_ref().and_then(agent) == self.trigger.as_ref().and_then(agent);
            self.panel.turn(call, same);
            self.trigger = next;
            if self.dismissed != self.trigger {
                self.dismissed = None;
            }
            self.pasted = false;
            self.file_error.clear();
            self.active = 0;
            self.dirty = true;
            self.reveal = true;
            self.accept = false;
            self.files_pending = false;
            self.request += 1;
            self.file_due = self
                .trigger
                .as_ref()
                .filter(|t| !t.command && t.call.is_none() && !owner.cwd.is_empty())
                .map(|_| Instant::now() + Duration::from_millis(45));
        }

        self.input = Some(*input);
    }
}
