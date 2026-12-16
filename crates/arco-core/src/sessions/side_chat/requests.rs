use super::*;

impl Thread {
    pub(super) fn check_side_options(
        &self,
        settings: &SideChatOptions,
        fork_model: Option<&str>,
    ) -> Result<()> {
        let state = self.state.lock().unwrap();
        let option = |id: &str| state.options.iter().find(|o| o.id == id);
        let model = option("model")
            .map(|o| o.current_value.as_str())
            .filter(|s| !s.is_empty())
            .or(state.summary.model.as_deref())
            .filter(|s| !s.is_empty());
        if model.is_none() || fork_model.is_some_and(|id| Some(id) != model) {
            return Err(bad_request(
                "Side chat settings require the same confirmed model as the main conversation",
            ));
        }
        if let Some(effort) = &settings.effort
            && !option("effort")
                .is_some_and(|o| o.choices.iter().any(|c| c.value == *effort && !c.danger))
        {
            return Err(bad_request("Unsupported side chat reasoning effort"));
        }
        if let Some(tier) = settings.service_tier.as_deref()
            && !(matches!(tier, "default" | "priority")
                && option("serviceTier").is_some_and(|o| {
                    o.choices.iter().any(|c| {
                        !c.danger && (c.value == tier || (tier == "priority" && c.value == "fast"))
                    })
                }))
        {
            return Err(bad_request("Unsupported side chat speed"));
        }
        Ok(())
    }

    pub(super) fn begin_side_chat(&self) -> SideQuestion<'_> {
        self.state.lock().unwrap().side_questions += 1;
        SideQuestion(self)
    }

    pub(super) fn side_source(&self) -> (ThreadSummary, Option<Arc<dyn Session>>) {
        let state = self.state.lock().unwrap();
        (state.summary.clone(), state.session.clone())
    }

    pub(super) fn side_reference(
        &self,
        prior: Option<&Cursor>,
        follow: bool,
    ) -> Result<(String, Option<Cursor>, Option<String>)> {
        let state = self.state.lock().unwrap();
        if !follow && prior.is_some() {
            return Ok((String::new(), None, None));
        }
        if prior.is_some_and(|cursor| cursor.history != state.history_since) {
            return Err(bad_request(
                "The main history changed. Keep the fixed snapshot or start a new side chat to follow the updated main conversation.",
            ));
        }
        let (reference, cursor, boundary) = Cursor::capture(&state, prior);
        Ok((reference, Some(cursor), boundary))
    }
}
