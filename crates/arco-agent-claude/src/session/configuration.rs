use super::*;

impl ClaudeSession {
    // Retain only picker inputs from a prompt-free probe, never a session or account data.
    pub(crate) fn catalogue(&self) -> Catalogue {
        let state = self.state.lock().unwrap();
        Catalogue(State {
            initialize: json!({
                "models":state.initialize["models"],
                "fast_mode_disabled_reason":state.initialize["fast_mode_disabled_reason"],
                "fast_mode_state":state.initialize["fast_mode_state"],
            }),
            commands: state.commands.clone(),
            mode: state.mode.clone(),
            ultracode: state.ultracode,
            ..State::default()
        })
    }
}

impl Catalogue {
    pub(crate) fn select(&self, selected: &BTreeMap<String, String>) -> Option<AgentOptions> {
        let model = selected.get("model")?;
        let models = self.0.initialize["models"].as_array()?;
        if !models
            .iter()
            .any(|m| m["value"] == *model || m["resolvedModel"] == *model)
        {
            return None;
        }
        Some(AgentOptions {
            options: self.0.options_for(selected),
            commands: self.0.commands.clone(),
        })
    }
}

impl State {
    pub(super) fn apply_settings(&mut self, settings: &Value) {
        let applied = &settings["applied"];
        let effective = &settings["effective"];
        let resolved = string(applied, "model");
        if self.model == "default"
            && let Some(id) = resolved
        {
            self.model = id.to_owned();
        }
        self.ultracode = applied["ultracode"].as_bool().or(self.ultracode);
        if let Some(models) = self.initialize["models"].as_array_mut() {
            for model in models {
                let Some(value) = string(model, "value") else {
                    continue;
                };
                let id = string(model, "resolvedModel").unwrap_or(value);
                let saved = &effective["modelSettings"];
                let level = (resolved == Some(id) || resolved == Some(value))
                    .then(|| string(applied, "effort"))
                    .flatten()
                    .or_else(|| string(effective, "effortLevel"))
                    .or_else(|| string(&saved[id], "effortLevel"))
                    .or_else(|| string(&saved[value], "effortLevel"));
                if let Some(level) = level {
                    model["defaultEffortLevel"] = json!(level);
                }
            }
        }
    }

    pub(super) fn status(&self) -> ThreadStatus {
        if !self.permissions.is_empty() {
            ThreadStatus::AwaitingInput
        } else if !self.prompts.is_empty() {
            ThreadStatus::Running
        } else {
            ThreadStatus::Idle
        }
    }

    pub(super) fn match_prompt(&mut self, row: &Value) {
        if !row["parent_tool_use_id"].is_null() {
            return;
        }
        let id = if row["type"] == "user" && row["isReplay"] == true {
            string(row, "uuid")
        } else {
            string(row, "user_message_uuid")
        };
        let Some(index) = id.and_then(|id| self.prompts.iter().position(|prompt| prompt == id))
        else {
            return;
        };
        // One that waits stays behind those that Claude took up before it.
        let taken = std::mem::take(&mut self.prompts).into_iter().enumerate();
        self.prompts = taken
            .filter(|(at, prompt)| {
                *at == 0 || *at > index || *at < index && self.waiting.contains(prompt)
            })
            .map(|(_, prompt)| prompt)
            .collect();
        self.waiting.retain(|id| self.prompts.contains(id));
    }

    pub(super) fn options(&self) -> Vec<ConfigOption> {
        let mut options = self.options_for(&BTreeMap::new());
        children::show(&mut options, self.child_tools);
        options
    }

    /// Claude says why fast mode cannot serve. Choosing Fast supplies the SDK opt-in, and a pending
    /// check may still pass; any other reason blocks it.
    pub(super) fn fast_mode_possible(&self) -> bool {
        self.fast_mode_block().is_none()
    }

    pub(super) fn fast_mode_block(&self) -> Option<&str> {
        self.initialize["fast_mode_disabled_reason"]
            .as_str()
            .filter(|reason| !matches!(*reason, "sdk_opt_in_required" | "pending"))
    }

    pub(super) fn fast_mode_report(&self) -> (Value, Value) {
        (
            self.initialize["fast_mode_state"].clone(),
            self.initialize["fast_mode_disabled_reason"].clone(),
        )
    }

    pub(super) fn options_for(&self, selected: &BTreeMap<String, String>) -> Vec<ConfigOption> {
        let current_model = selected.get("model").unwrap_or(&self.model);
        let mode = selected.get("mode").unwrap_or(&self.mode);
        let mut options = Vec::new();
        let models = self.initialize["models"].as_array();
        if let Some(models) = models {
            let alias = default_alias(models);
            let shown_model = shown_model(models, current_model, alias);
            let choices = models
                .iter()
                .filter_map(|model| {
                    let value = string(model, "value")?;
                    if alias.is_some() && value == "default" {
                        return None;
                    }
                    Some(ConfigChoice {
                        value: value.into(),
                        name: model_name(model, value),
                        description: options::model_description(model),
                        group: None,
                        danger: false,
                    })
                })
                .collect();
            options.push(option(
                "model",
                "Model",
                ConfigCategory::Model,
                shown_model,
                choices,
            ));
            let model = models
                .iter()
                .find(|model| model["value"] == *current_model)
                .or_else(|| {
                    models
                        .iter()
                        .find(|model| model["resolvedModel"] == *current_model)
                });
            self.effort_options(model, selected, &mut options);
            self.speed_options(selected, model, &mut options);
            if let Some(enabled) = self.ultracode {
                options.push(option(
                    "ultracode",
                    "Ultracode",
                    ConfigCategory::Other,
                    selected
                        .get("ultracode")
                        .map(String::as_str)
                        .unwrap_or(if enabled { "true" } else { "false" }),
                    vec![named("false", "Off"), named("true", "Ultracode")],
                ));
            }
        }
        Self::permission_modes(mode, options)
    }

    fn permission_modes(
        mode: &String,
        mut options: Vec<arco_proto::ConfigOption>,
    ) -> Vec<ConfigOption> {
        if !mode.is_empty() {
            // The five levels every agent shares, worded alike; Manual and Don't ask stay off the
            // list unless the session already runs in one of them.
            let modes = [
                (
                    "default",
                    "Default",
                    Some("Pause for confirmation before edits and commands"),
                ),
                ("manual", "Manual", None),
                (
                    "acceptEdits",
                    "Accept edits",
                    Some("Write files automatically; still ask before commands"),
                ),
                (
                    "plan",
                    "Plan",
                    Some("Read and plan; change nothing until the plan is approved"),
                ),
                ("dontAsk", "Don't ask", None),
                (
                    "auto",
                    "Auto",
                    Some("Approve routine actions automatically; ask for risky ones"),
                ),
                (
                    "bypassPermissions",
                    "Bypass permissions",
                    Some("Run all edits and commands without asking"),
                ),
            ];
            let choices = modes
                .into_iter()
                .filter(|(value, _, description)| description.is_some() || *value == mode)
                .map(|(value, name, description)| ConfigChoice {
                    description: description.map(str::to_owned),
                    ..named(value, name)
                })
                .collect();
            options.push(option(
                "mode",
                "Permission mode",
                ConfigCategory::Mode,
                mode,
                choices,
            ));
        }
        arco_agent_api::normalize_option_danger(&mut options);
        options
    }

    fn speed_options(
        &self,
        selected: &BTreeMap<String, String>,
        model: Option<&Value>,
        options: &mut Vec<arco_proto::ConfigOption>,
    ) {
        let current = selected
            .get("speed")
            .or(Some(&self.speed).filter(|speed| !speed.is_empty()))
            .map(String::as_str)
            .unwrap_or(if self.initialize["fast_mode_state"] == "on" {
                "fast"
            } else {
                "standard"
            });
        if model.is_some_and(|model| model["supportsFastMode"] == true)
            && (current == "fast" || self.fast_mode_possible())
        {
            options.push(option(
                "speed",
                "Speed",
                ConfigCategory::Other,
                current,
                vec![
                    named("standard", "Standard"),
                    ConfigChoice {
                        description: self.fast_mode_block().map(|reason| {
                            format!("Claude Code reports fast mode is unavailable ({reason})")
                        }),
                        ..named("fast", "Fast mode")
                    },
                ],
            ));
        }
    }

    fn effort_options(
        &self,
        model: Option<&Value>,
        selected: &BTreeMap<String, String>,
        options: &mut Vec<arco_proto::ConfigOption>,
    ) {
        let Some(model) = model.filter(|model| model["supportsEffort"] != false) else {
            return;
        };
        let levels: Vec<_> = model["supportedEffortLevels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|value| !value.is_empty() && *value != "default")
            .collect();
        let current = selected.get("effort").unwrap_or(&self.effort).as_str();
        if let Some(effort_value) = levels
            .contains(&current)
            .then_some(current)
            .or_else(|| options::default_effort(model, &levels))
        {
            options.push(option(
                "effort",
                "Effort",
                ConfigCategory::ThoughtLevel,
                effort_value,
                levels.into_iter().map(choice).collect(),
            ));
        }
    }

    pub(super) fn permission(&mut self, id: &str, source: &Value, events: &mut Vec<SessionEvent>) {
        let tool = string(source, "tool_name").unwrap_or("Tool");
        let input = source.get("input").cloned().unwrap_or_else(|| json!({}));
        let suggestions = Self::suggested_rules(source);
        let is_question = tool == "AskUserQuestion";
        let is_plan = matches!(tool, "ExitPlanMode" | "EnterPlanMode");
        let (title, detail) = Self::permission_detail(tool, is_question, source, &input);
        let body = if is_question {
            let questions = input["questions"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|question| {
                    let text = string(question, "question")?;
                    Some(Question {
                        id: text.into(),
                        header: string(question, "header").map(str::to_owned),
                        text: text.into(),
                        choices: question["options"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|option| {
                                Some(QuestionChoice {
                                    label: string(option, "label")?.into(),
                                    description: string(option, "description").map(str::to_owned),
                                })
                            })
                            .collect(),
                        multi_select: question["multiSelect"] == true,
                        allow_free_text: true,
                        optional: false,
                    })
                })
                .collect();
            RequestBody::Questions { questions }
        } else {
            let options = Self::permission_choices(is_plan, &suggestions);
            RequestBody::Permission { options }
        };
        let request = InteractionRequest {
            request_id: id.into(),
            call_id: string(source, "tool_use_id").map(str::to_owned),
            title,
            detail,
            body,
            resolution: None,
        };
        let draft = self.request_item(id, request, input, suggestions);
        events.push(SessionEvent::Item(draft));
        events.push(SessionEvent::Status(ThreadStatus::AwaitingInput));
    }

    fn permission_choices(
        is_plan: bool,
        suggestions: &[Value],
    ) -> Vec<arco_proto::PermissionOption> {
        let mut options = vec![permission_option(
            "allow",
            if is_plan { "Approve" } else { "Allow once" },
            PermissionOptionKind::AllowOnce,
        )];
        if !suggestions.is_empty() {
            options.push(permission_option(
                "always",
                "Always allow (Claude's suggested rules)",
                PermissionOptionKind::AllowAlways,
            ));
        }
        options.push(permission_option(
            "deny",
            "Deny",
            PermissionOptionKind::RejectOnce,
        ));
        options
    }

    fn permission_detail(
        tool: &str,
        is_question: bool,
        source: &Value,
        input: &Value,
    ) -> (String, Option<String>) {
        let title = match tool {
            "AskUserQuestion" => "Claude needs an answer".to_owned(),
            "ExitPlanMode" => "Approve Claude's plan".to_owned(),
            "EnterPlanMode" => "Allow Claude to enter plan mode".to_owned(),
            _ => format!("Allow {tool}?"),
        };
        let detail = if is_question {
            string(source, "decision_reason").map(str::to_owned)
        } else {
            let payload = ["plan", "command", "file_path"]
                .into_iter()
                .find_map(|key| string(input, key))
                .map(str::to_owned)
                .unwrap_or_else(|| input.to_string());
            Some(
                match string(source, "decision_reason").or_else(|| string(source, "blocked_path")) {
                    Some(reason) => format!("{reason}\n\n{payload}"),
                    None => payload,
                },
            )
        };
        (title, detail)
    }

    fn suggested_rules(source: &Value) -> Vec<Value> {
        source["permission_suggestions"]
            .as_array()
            .filter(|suggestions| {
                !suggestions.is_empty() && source["suppress_always_allow_rule"] != true
            })
            .cloned()
            .unwrap_or_default()
    }

    fn request_item(
        &mut self,
        id: &str,
        request: arco_proto::InteractionRequest,
        input: Value,
        suggestions: Vec<Value>,
    ) -> arco_agent_api::ItemDraft {
        let draft = self.timeline.draft(
            format!("request:{id}"),
            None,
            ItemKind::Request(request.clone()),
        );
        self.permissions.insert(
            id.into(),
            Permission {
                request,
                input,
                suggestions,
                draft: draft.clone(),
            },
        );
        draft
    }

    pub(super) fn cancel_permissions(&mut self, events: &mut Vec<SessionEvent>) {
        for (_, permission) in self.permissions.drain() {
            events.push(resolved(permission, RequestResolution::Cancelled));
        }
    }
}
