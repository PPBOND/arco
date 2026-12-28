use super::{Conversation, HashMap, HashSet, Pending, ThreadSummary, Value, assets};
use arco_proto::conversation::{Op, Phase, Receipt};

struct Delivery {
    destination: Option<ThreadSummary>,
    awaiting: bool,
    #[cfg(windows)]
    route: Option<Op>,
}

fn accepted(thread: ThreadSummary, op: Option<Op>) -> Delivery {
    Delivery {
        destination: Some(thread),
        awaiting: op.as_ref().is_some_and(|op| op.phase == Phase::Possible),
        #[cfg(windows)]
        route: op,
    }
}

/// Consume a receipt only for a matching operation and a valid destination.
fn validate_delivery(
    method: &str,
    params: &Value,
    mut value: Value,
) -> Result<Delivery, (&'static str, &'static str)> {
    let invalid = (
        "delivery_unknown",
        "The server returned an invalid send receipt. Check delivery before sending again.",
    );
    match method {
        "conversations.submit" => {
            let unknown = (
                "delivery_unknown",
                "Uncertain delivery. Open Usage on the desktop to review native history.",
            );
            let receipt = serde_json::from_value::<Receipt>(value).map_err(|_| unknown)?;
            if receipt.thread.id.is_empty()
                || receipt.op.operation_id.is_empty()
                || Some(receipt.op.operation_id.as_str()) != params["clientMessageId"].as_str()
            {
                return Err(unknown);
            }
            match receipt.op.phase {
                Phase::Confirmed | Phase::Settled | Phase::Possible => {
                    Ok(accepted(receipt.thread, Some(receipt.op)))
                }
                Phase::Rejected | Phase::Cancelled => Err((
                    "rejected",
                    "Rejected delivery. Open Usage on the desktop to choose a member.",
                )),
                _ => Err(unknown),
            }
        }
        "threads.start" => {
            let thread = value.get_mut("thread").ok_or(invalid)?.take();
            let thread = serde_json::from_value::<ThreadSummary>(thread).map_err(|_| invalid)?;
            if thread.id.is_empty() {
                return Err(invalid);
            }
            if let Some(parent) = params["parentId"].as_str()
                && !thread
                    .parent
                    .as_ref()
                    .is_some_and(|p| p.delegated && p.thread_id == parent)
            {
                return Err(invalid);
            }
            Ok(accepted(thread, None))
        }
        _ if value.is_object() => Ok(Delivery {
            destination: None,
            awaiting: false,
            #[cfg(windows)]
            route: None,
        }),
        _ => Err(invalid),
    }
}
impl Conversation {
    pub(super) fn finish_delivery(&mut self, id: u64, pending: Pending, value: Value) {
        let Pending::Sent { method, params, .. } = &pending else {
            unreachable!()
        };
        let delivery = match validate_delivery(method, params, value) {
            Ok(accepted) => accepted,
            Err((code, message)) => {
                self.product.pending.insert(id, pending);
                self.reject_reply(id, code.into(), message.into());
                return;
            }
        };
        if delivery.awaiting {
            self.status = if assets::language(&self.product.prefs).starts_with("zh") {
                "已提交，等待模型确认"
            } else {
                "Submitted, awaiting confirmation"
            }
            .into();
        }
        let Pending::Sent {
            thread,
            text,
            cleared_text,
            attachments,
            reviews,
            replies,
            method,
            params,
            generation,
        } = pending
        else {
            unreachable!()
        };
        self.product.continuity.recovered_blocks.remove(&thread);
        self.product.continuity.recovered_context.remove(&thread);
        // Even identical text typed into the cleared editor is a new draft.
        if !cleared_text && self.drafts.get(&thread) == Some(&text) {
            self.drafts.remove(&thread);
        }
        // Only what was sent leaves: an attachment added while waiting stays for the next.
        self.remove_attachments(&thread, &params, attachments);
        self.remove_sent_context(&thread, &reviews, &replies);
        if let Some(receipt) = params["clientMessageId"].as_str() {
            self.product.composer.review_receipts.remove(receipt);
        }
        self.product.pending_sends.remove(&thread);
        self.product.recovery.remove(&thread);
        self.mark_draft(&thread);
        // The project picker can change the empty draft's project without a new generation.
        let recovering = params["recoverOnly"] == true;
        let current = self.generation == generation;
        let current = if method == "threads.start" {
            let origin = self.product.composer.starts.remove(&thread);
            current
                && self.draft_owner() == thread
                && origin.is_some_and(|start| {
                    start.generation == generation
                        && params["clientMessageId"] == start.receipt
                        && self.in_start_project(&start.project)
                })
        } else {
            current
        };
        let follow = current && !delivery.awaiting && !recovering && self.draft_owner() == thread;
        if let Some(summary) = delivery.destination {
            #[cfg(windows)]
            if summary.id != thread
                && let Some(op) = delivery.route
            {
                self.bind_browser_handoff(&thread, &summary.id, &op);
            }
            self.open_destination(
                method,
                &thread,
                current,
                &params,
                summary,
                delivery.awaiting,
            );
        }
        if follow {
            self.follow_sent = Some(self.generation);
        }
    }

    fn in_start_project(&self, from: &str) -> bool {
        let to = &self.product.cwd;
        from == to
            || (!from.starts_with('/')
                && !to.starts_with('/')
                && crate::sidebar::path_key(from) == crate::sidebar::path_key(to))
    }

    fn remove_sent_context(
        &mut self,
        thread: &str,
        reviews: &[crate::review::Draft],
        replies: &[crate::replies::Reply],
    ) {
        if let Some(current) = self.product.composer.reviews.get_mut(thread) {
            let sent: HashSet<_> = reviews.iter().map(crate::review::Draft::id).collect();
            current.retain(|note| !sent.contains(note.id()));
        }
        if let Some(current) = self.product.composer.replies.get_mut(thread) {
            let sent: HashMap<_, _> = replies.iter().map(|reply| (&reply.id, reply)).collect();
            current.retain(|reply| sent.get(&reply.id).is_none_or(|sent| *sent != reply));
        }
    }

    /// The common case is the original draft followed by attachments added
    /// during delivery. Drain once, preserving duplicate counts and order.
    fn remove_attachments(&mut self, thread: &str, params: &Value, count: usize) {
        use crate::application::state::same_block;
        let Some(current) = self.product.composer.attachments.get_mut(thread) else {
            return;
        };
        let sent = params["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|part| part["type"] != "text")
            .take(count);
        if current.len() >= count
            && sent
                .clone()
                .zip(current.iter())
                .take_while(|(a, b)| same_block(a, b, false))
                .count()
                == count
        {
            current.drain(..count);
        } else {
            for part in sent {
                if let Some(index) = current
                    .iter()
                    .position(|candidate| same_block(part, candidate, false))
                {
                    current.remove(index);
                }
            }
        }
        if current.is_empty() {
            self.product.composer.attachments.remove(thread);
        }
    }

    fn open_destination(
        &mut self,
        method: &str,
        thread: &str,
        current: bool,
        params: &Value,
        summary: ThreadSummary,
        awaiting: bool,
    ) {
        self.product.continuity.routes.remove(thread);
        self.product.composer.drafts.child_models.remove(thread);
        let target = summary.id.clone();
        if method == "threads.start" {
            #[cfg(windows)]
            let keep_page = params["clientMessageId"]
                .as_str()
                .is_some_and(|receipt| self.finish_browser_start(thread, receipt, Some(&target)));
            let parent = params["parentId"].as_str();
            if parent.is_none() {
                self.product.worktrees.draft.started(params["cwd"].as_str());
            }
            self.upsert(vec![summary]);
            if current {
                let generation = self.generation;
                let preview = self.product.composer.starting.take();
                self.open(parent.map(str::to_owned).unwrap_or_else(|| target.clone()));
                #[cfg(windows)]
                if keep_page {
                    self.follow_browser_start(&target);
                }
                if parent.is_none()
                    && self.opening
                    && self.selected == target
                    && let Some(mut first) = preview.filter(|first| first.generation == generation)
                {
                    first.generation = self.generation;
                    self.product.composer.starting = Some(first);
                }
            }
            return;
        }
        self.upsert(vec![summary]);
        let mut ids = vec![thread.to_owned()];
        if target != thread {
            ids.push(target.clone());
        }
        self.request_bindings(ids);
        if current && self.selected == thread {
            // A confirmed send to the current member is already covered by its event stream.
            if target != self.selected {
                self.open(target);
            } else if awaiting || params["recoverOnly"] == true || !self.snapshot_ready {
                self.reopen();
            }
        }
    }
}
