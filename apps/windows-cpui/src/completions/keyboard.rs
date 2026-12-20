use super::*;

impl Conversation {
    pub(super) fn completion_owner(&self) -> std::rc::Rc<Owner> {
        let route = self.product.continuity.routes.get(self.draft_owner());
        let id = route
            .map(|selection| selection.target.agent_id.as_str())
            .or_else(|| {
                self.product
                    .thread
                    .as_ref()
                    .map(|thread| thread.agent_id.as_str())
            })
            .unwrap_or(&self.product.agent);
        let capabilities = self
            .product
            .agents
            .iter()
            .find(|agent| agent.id == id)
            .map(|a| {
                (
                    a.version.as_deref(),
                    a.installed,
                    a.capabilities.mention_targets,
                )
            });
        let cwd = self
            .product
            .thread
            .as_ref()
            .and_then(|t| t.cwd.as_deref())
            .unwrap_or(&self.product.cwd);
        let model = route.map(|s| s.target.model.as_str()).unwrap_or_default();
        if let Some(owner) = &self.product.completions.owner
            && owner.generation == self.generation
            && owner.thread == self.draft_owner()
            && owner.agent == id
            && owner.cwd == cwd
            && owner.model == model
            && owner
                .capabilities
                .as_ref()
                .map(|(v, i, m)| (v.as_deref(), *i, *m))
                == capabilities
        {
            return owner.clone();
        }
        std::rc::Rc::new(Owner {
            generation: self.generation,
            thread: self.draft_owner().to_owned(),
            agent: id.to_owned(),
            cwd: cwd.to_owned(),
            model: model.to_owned(),
            capabilities: capabilities.map(|(v, i, m)| (v.map(str::to_owned), i, m)),
        })
    }

    pub(crate) fn unresolved_model(&self) -> bool {
        let state = &self.product.completions;
        state.trigger.as_ref().is_some_and(|trigger| {
            !trigger.command
                && !trigger.query.is_empty()
                && Some(trigger) != state.dismissed.as_ref()
                && Some(trigger) != state.pasted.as_ref()
                && (state
                    .choices
                    .iter()
                    .any(|c| matches!(c.kind, Entry::Model(_)))
                    || (state.epoch_models.is_some() && state.models.is_none()))
        }) && state.owner.as_ref() == Some(&self.completion_owner())
    }

    pub(crate) fn composer_owns_keys(&self, ui: &Ui<'_>) -> bool {
        let state = &self.product.completions;
        state
            .input
            .as_ref()
            .is_some_and(|input| ui.is_focused(input))
            && state.owner.as_ref() == Some(&self.completion_owner())
    }

    pub(crate) fn completion_keys(&mut self, ui: &mut Ui<'_>) {
        let state = &self.product.completions;
        if state.trigger.is_none()
            || state.trigger == state.dismissed
            || !ui.input().preedit.is_empty()
            || !self.composer_owns_keys(ui)
        {
            return;
        }
        let state = &mut self.product.completions;
        if ui.take_key(Key::Escape) {
            state.dismissed = state.trigger.clone();
            return;
        }
        if state.choices.is_empty() {
            return;
        }
        // With a modifier the keys keep their meaning in the message: Shift+Enter a new line,
        // Shift+Tab the previous control, Shift+Up a longer selection.
        if ui.input().command || ui.input().shift {
            return;
        }
        if ui.take_key(Key::Up) {
            state.active = state.active.saturating_sub(1);
            state.reveal = true;
        }
        if ui.take_key(Key::Down) {
            state.active = (state.active + 1).min(state.choices.len() - 1);
            state.reveal = true;
        }
        if ui.take_key(Key::Enter) || ui.take_key(Key::Tab) {
            state.accept = true;
        }
    }
}
