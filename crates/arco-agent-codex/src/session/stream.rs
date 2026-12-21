use super::*;

impl State {
    // An interrupted turn can omit item/completed. Publish the text already
    // received before the turn boundary, without copying the accumulated body.
    pub(super) fn finish_streams(
        &mut self,
        turn: Option<&str>,
        mut publish: impl FnMut(ItemDraft),
    ) {
        let include_unassigned = turn.is_none() || self.active.as_deref() == turn;
        for (_, mut item) in self.items.extract_if(|_, item| {
            turn.is_none()
                || item.turn_id.as_deref() == turn
                || (include_unassigned
                    && item.turn_id.is_none()
                    && matches!(
                        item.kind,
                        ItemKind::AgentMessage { .. } | ItemKind::Reasoning { .. }
                    ))
        }) {
            if let ItemKind::AgentMessage { streaming, .. } | ItemKind::Reasoning { streaming, .. } =
                &mut item.kind
                && std::mem::take(streaming)
            {
                publish(item);
            }
        }
        self.reasoning.retain(|id, _| self.items.contains_key(id));
    }
}

#[test]
fn interrupted_streams_finish_once_and_keep_other_turns_intact() {
    let mut state = State {
        active: Some("now".into()),
        ..Default::default()
    };
    for (id, turn) in [
        ("partial", Some("now")),
        ("next", Some("later")),
        ("untagged", None),
    ] {
        state.items.insert(
            id.into(),
            draft(
                id,
                turn,
                ItemKind::AgentMessage {
                    text: "partial reply".into(),
                    streaming: true,
                },
            ),
        );
    }
    state.items.insert(
        "thought".into(),
        draft(
            "thought",
            Some("now"),
            ItemKind::Reasoning {
                text: "thinking".into(),
                streaming: true,
            },
        ),
    );
    let mut finished = Vec::new();
    state.finish_streams(Some("now"), |item| finished.push(item));
    assert_eq!(finished.len(), 3);
    assert!(finished.iter().all(|item| match &item.kind {
        ItemKind::AgentMessage { text, streaming } => !streaming && text == "partial reply",
        ItemKind::Reasoning { text, streaming } => !streaming && text == "thinking",
        _ => false,
    }));
    state.finish_streams(Some("now"), |_| panic!("duplicate final item"));
    assert_eq!(state.items.len(), 1);
    state.finish_streams(None, |item| assert_eq!(item.id, "next"));
    assert!(state.items.is_empty());
}

impl Live {
    pub(super) fn item_update(
        &self,
        state: &mut State,
        raw: &Value,
        turn: Option<&str>,
        started: bool,
    ) {
        if raw["type"] == "agentMessage"
            && let Some(id) = raw["id"].as_str()
        {
            if state.async_questions.contains(id) {
                return;
            }
            if crate::async_questions::private_question(raw) {
                self.emit(SessionEvent::NoSuggestion {
                    item_id: id.to_owned(),
                });
            }
            if let Some(question) = crate::async_questions::request(raw, turn) {
                state.items.remove(id);
                state.async_questions.insert(id.to_owned());
                self.emit(SessionEvent::Item(question));
                return;
            }
        }
        let Some(mut item) = mapping::item(raw, turn, started) else {
            if !started
                && raw["type"] == "agentMessage"
                && let Some(mut item) = raw["id"].as_str().and_then(|id| state.items.remove(id))
                && let ItemKind::AgentMessage { streaming, .. } = &mut item.kind
            {
                *streaming = false;
                self.emit(SessionEvent::Item(item));
            }
            return;
        };
        if matches!(item.kind, ItemKind::UserMessage { .. }) {
            let alias = if let Some(existing) = state.user_aliases.get(&item.id).cloned() {
                Some(existing)
            } else if let Some(local) = state.pending_users.pop_front() {
                state.user_aliases.insert(item.id.clone(), local.clone());
                self.emit(SessionEvent::UserMessageAlias {
                    item_id: local.clone(),
                    native_id: item.id.clone(),
                });
                Some(local)
            } else {
                None
            };
            if let Some(alias) = alias {
                item.id = alias;
            }
        }
        if started {
            if state.items.contains_key(&item.id) {
                return;
            }
            if matches!(item.kind, ItemKind::Reasoning { .. }) {
                let mut parts = BTreeMap::new();
                for (key, full_text) in [("summary", false), ("content", true)] {
                    for (index, part) in array(&raw[key]).iter().enumerate() {
                        if let Some(text) = part.as_str().filter(|text| !text.is_empty()) {
                            parts.insert((full_text, index as u64), text.into());
                        }
                    }
                }
                state.reasoning.insert(item.id.clone(), parts);
            }
            state.items.insert(item.id.clone(), item.clone());
        } else {
            if let Some(previous) = state.items.remove(&item.id) {
                reconcile(&mut item, previous);
            }
            state.reasoning.remove(&item.id);
        }
        self.emit(SessionEvent::Item(item));
    }

    pub(super) fn message_delta(&self, state: &mut State, params: &Value, turn: Option<&str>) {
        let Some(id) = params["itemId"].as_str() else {
            return;
        };
        if state.async_questions.contains(id) {
            return;
        }
        let Some(delta) = params["delta"].as_str().filter(|delta| !delta.is_empty()) else {
            return;
        };
        if let Some(item) = state.items.get_mut(id) {
            if let ItemKind::AgentMessage { text, .. } = &mut item.kind {
                text.push_str(delta);
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta: delta.into(),
                });
            }
        } else {
            let item = draft(
                id,
                turn,
                ItemKind::AgentMessage {
                    text: delta.into(),
                    streaming: true,
                },
            );
            state.items.insert(id.into(), item.clone());
            self.emit(SessionEvent::Item(item));
        }
    }

    pub(super) fn reasoning_delta(
        &self,
        state: &mut State,
        params: &Value,
        turn: Option<&str>,
        full_text: bool,
    ) {
        let Some(id) = params["itemId"].as_str() else {
            return;
        };
        let Some(delta) = params["delta"].as_str() else {
            return;
        };
        let index = params[if full_text {
            "contentIndex"
        } else {
            "summaryIndex"
        }]
        .as_u64()
        .unwrap_or_default();
        let item = state.items.entry(id.into()).or_insert_with(|| {
            let item = draft(
                id,
                turn,
                ItemKind::Reasoning {
                    text: String::new(),
                    streaming: true,
                },
            );
            self.emit(SessionEvent::Item(item.clone()));
            item
        });
        if let ItemKind::Reasoning { text, .. } = &mut item.kind {
            let parts = state.reasoning.entry(id.into()).or_default();
            if let Some(delta) = append_reasoning(parts, text, (full_text, index), delta) {
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta,
                });
            } else {
                self.emit(SessionEvent::Item(item.clone()));
            }
        }
    }

    pub(super) fn tool_delta(&self, state: &mut State, params: &Value) {
        let id = params["itemId"].as_str().unwrap_or_default();
        let Some(delta) = params["delta"]
            .as_str()
            .or_else(|| params["message"].as_str())
            .filter(|delta| !delta.is_empty())
        else {
            return;
        };
        let Some(item) = state.items.get_mut(id) else {
            return;
        };
        if let ItemKind::ToolCall(tool) = &mut item.kind {
            let (before, after) = tool.append_output(delta);
            // Older browsers see complete checkpoints with a linear total size.
            if before.checked_ilog2() != after.checked_ilog2() {
                self.emit(SessionEvent::Item(item.clone()));
            } else {
                self.emit(SessionEvent::TextDelta {
                    item_id: id.into(),
                    delta: delta.into(),
                });
            }
        }
    }
}

/// Only nonempty parts are stored. Summary parts precede full text. The
/// common case touches only the incoming fragment, even on a long turn.
fn append_reasoning(
    parts: &mut BTreeMap<(bool, u64), String>,
    text: &mut String,
    key: (bool, u64),
    delta: &str,
) -> Option<String> {
    if delta.is_empty() {
        return Some(String::new());
    }
    let last = parts.last_key_value().map(|(&key, _)| key);
    parts.entry(key).or_default().push_str(delta);
    if last.is_none_or(|last| last <= key) {
        let start = text.len();
        if last.is_some_and(|last| last != key) {
            text.push_str("\n\n");
        }
        text.push_str(delta);
        return Some(text[start..].to_owned());
    }
    // Late fragments may insert text before an existing section.
    let joined = parts
        .values()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n\n");
    let suffix = joined.strip_prefix(text.as_str()).map(str::to_owned);
    *text = joined;
    suffix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasoning_keeps_the_original_suffix_or_replacement_contract() {
        let mut parts = BTreeMap::new();
        let mut text = String::new();
        for (key, delta) in [
            ((false, 0), ""),
            ((false, 1), "中"),
            ((false, 1), "🙂"),
            ((true, 0), "full"),
            ((false, 0), "early"),
            ((false, 1), "more"),
            ((true, 2), ""),
            ((true, 0), "!"),
            ((true, 1), "end"),
        ] {
            let old = text.clone();
            let suffix = append_reasoning(&mut parts, &mut text, key, delta);
            let expected = parts
                .values()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join("\n\n");
            assert_eq!(suffix.as_deref(), expected.strip_prefix(&old));
            assert_eq!(text, expected);
        }
        assert_eq!(text, "early\n\n中🙂more\n\nfull!\n\nend");
    }

    #[test]
    #[ignore = "paired release timings for sequential reasoning fragments"]
    fn perf_reasoning_append() {
        for count in [1024, 2048, 4096] {
            for incremental in [false, true, true, false] {
                let mut parts = BTreeMap::<(bool, u64), String>::new();
                let mut text = String::new();
                let started = Instant::now();
                for _ in 0..count {
                    let delta = std::hint::black_box("abcdefgh");
                    let suffix = if incremental {
                        append_reasoning(&mut parts, &mut text, (false, 0), delta)
                    } else {
                        parts.entry((false, 0)).or_default().push_str(delta);
                        let joined = parts
                            .values()
                            .filter(|p| !p.is_empty())
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join("\n\n");
                        let suffix = joined.strip_prefix(text.as_str()).map(str::to_owned);
                        text = joined;
                        suffix
                    };
                    std::hint::black_box(suffix);
                }
                let ns = started.elapsed().as_nanos();
                assert_eq!(text, "abcdefgh".repeat(count));
                println!("reasoning parts={count} incremental={incremental} ns={ns}");
            }
        }
    }
}
