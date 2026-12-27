use super::{Conversation, Detail, Pending, Value, json};
use crate::application::WorkspaceRequest;

// A read that raced a write can contain other windows' notes but miss our last appends.
pub(super) fn merge_saved_notes(previous: &Value, review: &mut Value, saved: &mut usize) {
    let count = std::mem::take(saved);
    if count == 0 || previous["snapshot"] != review["snapshot"] {
        return;
    }
    let (Some(before), Some(after)) =
        (previous["notes"].as_array(), review["notes"].as_array_mut())
    else {
        return;
    };
    let ids: std::collections::HashSet<_> = after
        .iter()
        .filter_map(|note| note["id"].as_str())
        .collect();
    let missing: Vec<_> = before[before.len().saturating_sub(count)..]
        .iter()
        .filter(|note| note["id"].as_str().is_some_and(|id| !ids.contains(id)))
        .cloned()
        .collect();
    after.extend(missing);
}

impl Conversation {
    pub(crate) fn workspace_reply(&mut self, key: &str, revision: u64, mut value: Value) {
        if revision != self.workspace.request_revision(key) {
            return;
        }
        match key {
            "workspace:files" => self.workspace.listing = value,
            "workspace:status" => {
                self.workspace.status = value;
                self.workspace_files_status();
            }
            "workspace:file" if matches!(self.workspace.detail, Detail::File { .. }) => {
                self.install_preview(value);
            }
            "workspace:review" if self.workspace.detail == Detail::WorktreeReview => {
                self.review_reply(value);
            }
            "workspace:commit-diff" if matches!(self.workspace.detail, Detail::CommitDiff(_)) => {
                value["snapshot"] = json!(self.workspace.detail.commit_id());
                self.workspace.set_review(value);
            }
            "workspace:log" => self.workspace.log.receive(value),
            "workspace:find-commit" => self.commit_found(value),
            "workspace:trace"
                if matches!(self.workspace.detail, Detail::File { .. })
                    && !self.ensure_preview_owner() => {}
            "workspace:trace" if self.workspace.side_paused => {
                self.workspace.deferred_trace = Some((revision, value));
            }
            "workspace:trace" => self.trace_line_reply(value),
            "workspace:commit" if matches!(self.workspace.detail, Detail::Commit(_)) => {
                let Some(id) = value["id"].as_str().filter(|id| !id.is_empty()) else {
                    self.workspace.error = "The commit response is missing its identifier.".into();
                    return;
                };
                self.workspace.detail = Detail::Commit(id.into());
                self.workspace.commit = value;
            }
            _ => {}
        }
    }

    fn review_reply(&mut self, mut value: Value) {
        merge_saved_notes(
            &self.workspace.review,
            &mut value,
            &mut self.workspace.saved_notes,
        );
        if self.workspace.review["snapshot"].is_string()
            && self.workspace.review["snapshot"] == value["snapshot"]
        {
            // The server omits rows for a known snapshot. Preserve the
            // live view, including any context expanded since the read.
            value["rows"] = self.workspace.review["rows"].take();
            value["gaps"] = self.workspace.review["gaps"].take();
            self.workspace.review = value;
            self.workspace.note_marks.rebuild(&self.workspace.review);
            return;
        }
        self.workspace.context_rows = 0;
        self.workspace.note_jump = None;
        self.workspace.code = Default::default();
        if self.workspace.review["snapshot"].is_string()
            && self.workspace.review["snapshot"] != value["snapshot"]
        {
            self.workspace.block_note();
        }
        self.workspace.set_review(value);
    }
    pub(crate) fn workspace_note_reply(
        &mut self,
        id: u64,
        generation: u64,
        text: String,
        selection: (String, u32, u32),
        value: Value,
    ) {
        let reloading =
            matches!(self.workspace.detail, Detail::File { .. }) && !self.ensure_preview_owner();
        if self.workspace.note_request != Some(id) {
            if self.workspace.finish_parked_note(id, &text, &selection) && !reloading {
                if matches!(self.workspace.detail, Detail::File { .. }) {
                    self.request_file_preview();
                } else {
                    self.reload_detail();
                }
            }
            return;
        }
        let restored = generation != self.workspace.detail_revision;
        if restored && matches!(self.workspace.detail, Detail::File { .. }) {
            // Only the current owner can supply the file's metadata.
            self.request_file_preview();
        }
        let attempt = self.workspace.note_attempt.take();
        self.workspace.note_request = None;
        let target = match self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => attempt
                .as_ref()
                .filter(|(params, _)| {
                    params["snapshot"] == self.workspace.review["snapshot"]
                        && params["oldPath"].as_str() == self.workspace.old_path.as_deref()
                })
                .map(|_| &mut self.workspace.review),
            Detail::File { .. } => attempt
                .as_ref()
                .filter(|(params, _)| {
                    !restored && params["resolvedPath"] == self.workspace.file["resolvedPath"]
                })
                .and_then(|_| self.workspace.file.get_mut("review")),
            _ => return,
        };
        if let Some(target) = target
            && let Some(notes) = target["notes"].as_array_mut()
            && !notes.iter().any(|note| note["id"] == value["id"])
        {
            notes.push(value);
            self.workspace.saved_notes += 1;
            self.workspace.note_marks.rebuild(target);
        }
        let next = self.workspace.after_save.take();
        if self.workspace.note == text && self.workspace.selection.as_ref() == Some(&selection) {
            self.workspace.note.clear();
            // A newer snapshot cannot safely reuse an old line number.
            self.workspace.selection = next.filter(|_| !self.workspace.note_blocked);
            self.workspace.note_anchor = None;
            self.workspace.note_blocked = false;
            self.workspace.stale_note = None;
        }
    }
    pub(crate) fn reject_workspace_note(&mut self, id: u64, message: String) {
        // A file may have been reopened with its original draft while the save was in flight.
        let workspace = &mut self.workspace;
        if workspace.note_request != Some(id) {
            return;
        }
        workspace.note_request = None;
        workspace.after_save = None;
        workspace.note_blocked |= message.contains("snapshot changed")
            || message.contains("diff changed")
            || message.contains("file target changed");
        workspace.error = message;
    }

    pub(super) fn note_pending(&self) -> bool {
        self.workspace
            .note_request
            .is_some_and(|id| self.product.pending.contains_key(&id))
    }
    pub(super) fn save_note(&mut self) {
        if matches!(self.workspace.detail, Detail::File { .. }) && !self.ensure_preview_owner() {
            return;
        }
        if self.note_pending()
            || self.workspace.note_blocked
            || self.workspace.file_unsettled()
            || self.workspace.note.trim().is_empty()
            || self.workspace.note.trim().len() > 4096
        {
            return;
        }
        let Some((side, start, end)) = self.workspace.selection.clone() else {
            return;
        };
        if self.workspace.turn.is_some() {
            self.stage_turn_note(side, start, end);
            return;
        }
        let review = match &self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => &self.workspace.review,
            Detail::File { .. } => &self.workspace.file["review"],
            _ => return,
        };
        let Some(snapshot) = review["snapshot"]
            .as_str()
            .filter(|snapshot| !snapshot.is_empty())
        else {
            return;
        };
        let context_line = self
            .workspace
            .context_lines()
            .map(|(old, new)| if side == "old" { new } else { old });
        let text = self.workspace.note.clone();
        let mut params = json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":snapshot,"side":side,"startLine":start.min(end),"endLine":start.max(end),"contextLine":context_line,"text":text,"commit":self.workspace.detail.commit_id()});
        if matches!(self.workspace.detail, Detail::File { .. }) {
            params["resolvedPath"] = self.workspace.file["resolvedPath"].clone();
        }
        let id = self
            .workspace
            .note_attempt
            .as_ref()
            .filter(|(previous, _)| previous == &params)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string());
        self.workspace.note_attempt = Some((params.clone(), id.clone()));
        params["id"] = json!(id);
        self.workspace.error.clear();
        self.workspace.note_request = Some(self.product.next + 1);
        self.rpc(
            "workspace.saveReview",
            params,
            Pending::Workspace(WorkspaceRequest::ReviewNote {
                stage: self.review_stage_target(),
                generation: self.workspace.detail_revision,
                text,
                selection: (side, start, end),
            }),
        );
    }
}
