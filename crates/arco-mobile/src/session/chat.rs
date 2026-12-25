use super::*;

impl Session {
    pub(super) fn reset_thread(&mut self) {
        self.reset_connection();
        self.thread_agent.clear();
        self.thread_accepts_input = false;
        self.observed_worker_steer = false;
        self.view.thread.clear();
        self.view.title.clear();
        self.view.items.clear();
        self.view.queue.clear();
        self.view.preview.clear();
        self.view.image.clear();
        self.view.older = false;
        self.before = 0;
    }

    async fn leave(&mut self) -> Result<()> {
        if !self.view.thread.is_empty() {
            self.rpc::<Value>("threads.close", json!({"threadId":self.view.thread}))
                .await?;
        }
        self.reset_thread();
        Ok(())
    }

    pub(super) async fn execute(&mut self, op: Operation) -> Result<()> {
        use Operation::*;
        match op {
            Hosts => return self.catalog(),
            Inspect { offer } => {
                self.catalog()?;
                let inv = Invitation::parse(&offer).map_err(|_| Failure::InvalidOffer)?;
                self.view.origin = inv.target().origin;
                self.offer = Some(inv);
                return Ok(());
            }
            Pair => return self.enroll().await,
            Select { .. } | Resume { .. } => {
                let (id, project, thread) = match op {
                    Select { id } => (id, String::new(), String::new()),
                    Resume {
                        id,
                        project,
                        thread,
                    } => (id, project, thread),
                    _ => unreachable!(),
                };
                self.catalog()?;
                let card = Card::load(&*self.vault, &id)?;
                self.others.0 = self.others.0.saturating_sub(card.journal.len());
                self.others.1 = self.others.1.saturating_sub(card.bytes());
                self.card = Some(card);
                self.view.project = project;
                self.view.thread = thread;
                return self.resume().await;
            }
            Rename { id, name }
                if self.card.is_none() && !name.trim().is_empty() && name.len() <= 128 =>
            {
                let mut card = Card::load(&*self.vault, &id)?;
                card.name = name;
                card.save(&*self.vault)?;
                return self.catalog();
            }
            Forget { id } if self.card.is_none() && valid_id(&id) => {
                if !self.vault.remove(id) {
                    return Err(Failure::Locked);
                }
                return self.catalog();
            }
            _ if !self.view.online => return Err(Failure::HostUnavailable),
            Projects => {
                self.leave().await?;
                self.view.project.clear();
                self.view.threads.clear();
                self.projects().await?
            }
            Project { path } if self.view.projects.iter().any(|p| p.id == path) => {
                self.leave().await?;
                self.view.project = path;
                self.view.threads.clear();
                self.threads(None).await?
            }
            MoreThreads if self.cursor.is_some() => self.threads(self.cursor.clone()).await?,
            Open { id } if self.view.threads.iter().any(|t| t.id == id) => {
                self.leave().await?;
                self.view.thread = id;
                self.refresh().await?
            }
            Earlier if self.view.older => {
                let response=self.rpc::<ThreadItemsResult>("threads.items",json!({"threadId":self.view.thread,
                    "before":self.before,"snapshotSeq":self.snapshot_seq,"limit":40,"deferTerminalOutput":true,
                    "deferImages":true})).await;
                let page = match response {
                    Ok(page) => page,
                    Err(Failure::StaleView) => return self.refresh().await,
                    Err(e) => return Err(e),
                };
                self.view.older = page.has_more;
                self.before = page.items.first().map_or(0, |i| i.ordinal);
                let known: std::collections::HashSet<_> =
                    self.view.items.iter().map(|i| i.id.as_str()).collect();
                let older = page
                    .items
                    .into_iter()
                    .filter(|i| !known.contains(i.id.as_str()))
                    .filter_map(row)
                    .collect::<Vec<_>>();
                self.view.items.splice(0..0, older);
            }
            Start { agent, text }
                if self.view.thread.is_empty()
                    && !self.view.project.is_empty()
                    && self.view.agents.iter().any(|a| a.id == agent)
                    && !text.trim().is_empty() =>
            {
                self.mutate("threads.start",json!({"agentId":agent,"cwd":self.view.project,"options":{},"content":[ContentBlock::Text{text}]})).await?;
            }
            Send { text, steer }
                if !self.view.thread.is_empty()
                    && self.thread_accepts_input
                    && (!steer || self.view.steer)
                    && !text.trim().is_empty() =>
            {
                self.mutate("threads.send",json!({"threadId":self.view.thread,"mode":if steer{"steer"}else{"queue"},"content":[ContentBlock::Text{text}]})).await?;
            }
            CancelQueued { id } if self.view.queue.iter().any(|q| q.id == id) => {
                self.rpc::<Value>(
                    "threads.cancelQueued",
                    json!({"threadId":self.view.thread,"queueId":id}),
                )
                .await?;
            }
            Recover { id } => {
                let attempt = self
                    .card
                    .as_ref()
                    .unwrap()
                    .journal
                    .iter()
                    .find(|a| a.id == id)
                    .ok_or(Failure::StaleView)?;
                if !matches!(attempt.method.as_str(), "threads.start" | "threads.send") {
                    return Err(Failure::DeliveryUnknown);
                }
                let mut params = attempt.params.clone();
                params["recoverOnly"] = true.into();
                self.deliver(id, attempt.method.clone(), params, true)
                    .await?;
            }
            Discard { id } => self.card.as_mut().unwrap().clear(&*self.vault, &id)?,
            Interrupt { turn }
                if !turn.is_empty() && turn == self.view.turn && !self.incarnation.is_empty() =>
            {
                self.mutate("threads.interrupt",json!({"threadId":self.view.thread,"incarnation":self.incarnation,"turnId":turn})).await?;
            }
            DismissReply { action }
                if !self.incarnation.is_empty()
                    && self
                        .view
                        .approvals
                        .iter()
                        .any(|a| a.id == action && a.suggested) =>
            {
                self.mutate("threads.respond",json!({"threadId":self.view.thread,"requestId":self.requests.get(&action),"incarnation":self.incarnation,"actionId":action,"resolution":RequestResolution::Cancelled})).await?;
            }
            Respond {
                action,
                option,
                answers,
            } if !self.incarnation.is_empty() => {
                let a = self
                    .view
                    .approvals
                    .iter()
                    .find(|a| a.id == action)
                    .ok_or(Failure::StaleView)?;
                let resolution = if let Some(option_id) =
                    option.filter(|id| a.permissions.iter().any(|o| o.id == *id))
                {
                    RequestResolution::Selected { option_id }
                } else if !a.questions.is_empty()
                    && answers.len() == a.questions.len()
                    && a.questions.iter().all(|q| {
                        answers.get(&q.id).is_some_and(|v| {
                            !v.is_empty()
                                && (q.multiple || v.len() == 1)
                                && v.iter().all(|s| {
                                    !s.is_empty()
                                        && (q.free_text || q.choices.iter().any(|c| c.id == *s))
                                })
                        })
                    })
                {
                    RequestResolution::Answered {
                        answers: answers.into_iter().collect(),
                    }
                } else {
                    return Err(Failure::StaleView);
                };
                self.mutate("threads.respond",json!({"threadId":self.view.thread,"requestId":self.requests.get(&action),"incarnation":self.incarnation,"actionId":action,"resolution":resolution})).await?;
            }
            Preview { path, diff } => self.preview(path, diff).await?,
            HidePreview => {
                self.view.preview.clear();
                self.view.image.clear();
            }
            Revoke => {
                let card = self.card.as_ref().unwrap();
                let id = card.id.clone();
                self.rpc::<Value>("remote.revokeDevice", json!({"deviceId":card.device}))
                    .await
                    .map_err(|_| Failure::RevokeUnconfirmed)?;
                self.socket = None;
                if !self.vault.remove(id) {
                    return Err(Failure::Locked);
                }
                self.catalog()?;
                self.view.revoked = true;
            }
            _ => return Err(Failure::StaleView),
        }
        if self.dirty {
            self.refresh().await?
        }
        Ok(())
    }

    async fn mutate(&mut self, method: &str, mut params: Value) -> Result<()> {
        let id = Uuid::new_v4().to_string();
        let stored = if matches!(method, "threads.start" | "threads.send") {
            params["clientMessageId"] = json!(id);
            params.clone()
        } else {
            json!({"threadId":self.view.thread,"actionId":params["actionId"],"turnId":params["turnId"]})
        };
        self.card.as_mut().unwrap().stage(
            &*self.vault,
            Attempt {
                project: self.view.project.clone(),
                id: id.clone(),
                method: method.into(),
                params: stored,
            },
            self.others,
        )?;
        self.deliver(id, method.into(), params, false).await
    }

    async fn deliver(
        &mut self,
        id: String,
        method: String,
        params: Value,
        recovery: bool,
    ) -> Result<()> {
        let response = self.rpc::<Value>(&method, params).await;
        let sending = matches!(method.as_str(), "threads.start" | "threads.send");
        let result = match response {
            Ok(result) => result,
            Err(error) => {
                let refused = matches!(
                    error,
                    Failure::PermissionDenied | Failure::StaleView | Failure::Busy
                );
                if refused && !recovery {
                    self.card.as_mut().unwrap().clear(&*self.vault, &id)?;
                }
                if refused && !self.view.thread.is_empty() {
                    self.refresh().await?
                }
                return Err(error);
            }
        };
        let destination = if method == "threads.start" {
            Some(
                result["thread"]["id"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Failure::DeliveryUnknown)?
                    .to_owned(),
            )
        } else {
            None
        };
        let card = self.card.as_mut().ok_or(Failure::Locked)?;
        let confirmed = card
            .journal
            .iter()
            .find(|a| a.id == id && sending)
            .and_then(|a| {
                let project = if a.project.is_empty() {
                    a.params["cwd"].as_str()?
                } else {
                    &a.project
                };
                Some(ConfirmedDraft {
                    project: project.to_owned(),
                    thread: a.params["threadId"].as_str().unwrap_or_default().to_owned(),
                    text: a.params["content"][0]["text"].as_str()?.to_owned(),
                })
            });
        card.clear(&*self.vault, &id)?;
        self.view.confirmed = confirmed;
        if let Some(thread) = destination
            && (!recovery
                || (self.view.thread.is_empty()
                    && self
                        .view
                        .confirmed
                        .as_ref()
                        .is_some_and(|d| d.project == self.view.project)))
        {
            self.reset_thread();
            self.view.thread = thread;
        }
        if !self.view.thread.is_empty() {
            self.refresh().await?
        } else if !self.view.project.is_empty() {
            self.threads(None).await?
        }
        Ok(())
    }

    pub(super) async fn refresh(&mut self) -> Result<()> {
        self.dirty = false;
        if self.view.thread.is_empty() {
            return Ok(());
        }
        // An image in a message shows as a word here, so its data stays on the host.
        let RelayThreadOpenResult {
            snapshot: page,
            actions,
        } = self
            .rpc(
                "threads.open",
                json!({"threadId":self.view.thread,"limit":40,"deferTerminalOutput":true,
                    "deferImages":true}),
            )
            .await?;
        if page.thread.id != self.view.thread
            || page.thread.cwd.as_deref() != Some(&self.view.project)
        {
            return Err(Failure::StaleView);
        }
        self.update_input_capability(&page.thread);
        self.thread_agent = page.thread.agent_id;
        self.actions(actions);
        self.dirty = self.observed > page.seq;
        self.view.title = page.thread.title;
        self.view.older = page.has_more;
        self.before = page.items.first().map_or(0, |i| i.ordinal);
        self.view.items = page.items.into_iter().filter_map(row).collect();
        self.view.seq = page.seq;
        self.snapshot_seq = page.seq;
        self.view.queue = queued(page.queue);
        Ok(())
    }

    fn update_input_capability(&mut self, summary: &arco_proto::ThreadSummary) {
        let running = summary.status == arco_proto::ThreadStatus::Running;
        // Its parent's session passes messages on to such a child while it works.
        let guided = summary.parent_led && running;
        self.thread_accepts_input =
            guided || (summary.resumable && summary.can_accept_direct_input != Some(false));
        self.observed_worker_steer =
            guided || (summary.can_accept_direct_input == Some(true) && running);
    }

    pub(super) fn actions(&mut self, guards: RelayActions) {
        self.incarnation = guards.incarnation.unwrap_or_default();
        self.view.turn = guards.turn_id.unwrap_or_default();
        self.view.steer = self.thread_accepts_input
            && (self.observed_worker_steer || !self.view.turn.is_empty())
            && guards.pending_actions.is_empty()
            && self.mid_turn.contains(&self.thread_agent);
        self.requests.clear();
        self.view.approvals.clear();
        for action in guards.pending_actions {
            if action.uncertain
                || action.request.resolution.is_some()
                || self.incarnation.is_empty()
                || action.action_id.is_empty()
                || action.request_id != action.request.request_id
            {
                continue;
            }
            self.requests
                .insert(action.action_id.clone(), action.request_id);
            self.view
                .approvals
                .push(Approval::from_request(action.action_id, action.request));
        }
    }

    pub(super) async fn event(&mut self, event: Result<ServerEvent>) -> Result<()> {
        match event {
            Ok(ServerEvent::Thread {
                thread_id,
                seq,
                event,
            }) if self.view.thread == thread_id && seq > self.view.seq => {
                if seq != self.view.seq + 1 {
                    self.dirty = true;
                    return Ok(());
                }
                self.view.seq = seq;
                let mut guards = false;
                match event {
                    ThreadEvent::TextDelta { item_id, delta } => {
                        if let Some(item) =
                            self.view.items.iter_mut().rev().find(|i| i.id == item_id)
                        {
                            // Tool rows show summaries. Advance the sequence in the same
                            // batch as prose without transmitting hidden terminal output.
                            let delta = match item.title.as_str() {
                                "Agent" | "Reasoning" => delta,
                                "Tool" => String::new(),
                                _ => {
                                    self.dirty = true;
                                    return Ok(());
                                }
                            };
                            item.detail.push_str(&delta);
                            if self.delta.as_ref().is_some_and(|(_, b)| {
                                b.item != item_id
                                    || b.generation != self.view.generation
                                    || b.last_seq + 1 != seq
                                    || b.delta.len() + delta.len() > 32768
                            }) {
                                self.flush().await?;
                            }
                            let (_, batch) = self.delta.get_or_insert_with(|| {
                                (
                                    Instant::now() + Duration::from_millis(16),
                                    Batch {
                                        generation: self.view.generation,
                                        first_seq: seq,
                                        last_seq: seq,
                                        snapshot: None,
                                        item: item_id,
                                        delta: String::new(),
                                        completed: false,
                                    },
                                )
                            });
                            batch.delta.push_str(&delta);
                            batch.last_seq = seq;
                            if batch.delta.len() >= 32768 {
                                self.flush().await?
                            }
                            return Ok(());
                        }
                        // A command that still runs can be older than the loaded page.
                        self.dirty |= !self.view.older;
                        return Ok(());
                    }
                    ThreadEvent::ItemAdded { item } | ThreadEvent::ItemUpdated { item } => {
                        guards = matches!(
                            item.kind,
                            ItemKind::Request(_)
                                | ItemKind::TurnEnd { .. }
                                | ItemKind::UserMessage { .. }
                        );
                        let visible = item.ordinal >= self.before;
                        if let Some(entry) = row(item) {
                            if let Some(old) =
                                self.view.items.iter_mut().rev().find(|v| v.id == entry.id)
                            {
                                *old = entry;
                            } else if visible {
                                self.view.items.push(entry);
                            }
                        }
                    }
                    ThreadEvent::Summary { thread } => {
                        self.update_input_capability(&thread);
                        self.view.title = thread.title;
                        guards = true
                    }
                    ThreadEvent::Queue { messages } => self.view.queue = queued(messages),
                    _ => (),
                }
                self.flush().await?;
                if guards {
                    let actions = self
                        .rpc("threads.relayActions", json!({"threadId":self.view.thread}))
                        .await?;
                    self.actions(actions)
                }
                if !self.dirty && !self.resync {
                    self.publish(false).await?
                }
            }
            Ok(
                ServerEvent::AppResync {}
                | ServerEvent::ProjectsUpdated { .. }
                | ServerEvent::AgentsUpdated { .. },
            ) => self.resync = true,
            Err(_) => self.dirty = true,
            _ => (),
        }
        Ok(())
    }
}
