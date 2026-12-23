use super::{
    BLAME_PREFETCH_DELAY, Conversation, Detail, Pending, Picture, Rc, RefCell, Value, json,
    markdown_headings, spare_cores,
};
use crate::application::WorkspaceRequest;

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
                self.workspace.review = value;
                self.workspace.index_gaps();
            }
            "workspace:log" => self.workspace.log.receive(value),
            "workspace:find-commit" => self.commit_found(value),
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

    fn install_preview(&mut self, mut value: Value) {
        if self.file_reply(&mut value) {
            return;
        }
        self.workspace.note_marks.rebuild(&value["review"]);
        self.workspace.file = value;
        self.workspace.blame_prefetch = (self.workspace.detail == (Detail::File { blame: false })
            && self.workspace.file["review"].is_object()
            && !self.workspace.lines.is_empty()
            && spare_cores())
        .then(|| {
            (
                self.workspace.detail_revision,
                std::time::Instant::now() + BLAME_PREFETCH_DELAY,
            )
        });
        if self.workspace.detail == (Detail::File { blame: true }) {
            if self.workspace.file["review"].is_object() {
                self.workspace.source = true;
                self.request_blame();
            } else {
                self.workspace.detail = Detail::File { blame: false };
            }
        }
    }

    fn file_reply(&mut self, value: &mut Value) -> bool {
        if *value == self.workspace.file {
            // HEAD can move without changing a single worktree byte.
            if self.workspace.detail == (Detail::File { blame: true }) {
                self.workspace.blame.reset();
                self.request_blame();
            }
            return true;
        }
        self.workspace.blame.reset();
        if self.workspace.selection.is_some()
            && self.workspace.file["review"]["snapshot"].is_string()
            && self.workspace.file["review"]["snapshot"] != value["review"]["snapshot"]
        {
            self.workspace.note_blocked = true;
        }
        let preview =
            match serde_json::from_value::<arco_proto::rpc::WorkspaceFileResult>(value.clone()) {
                Ok(preview) => preview,
                Err(error) => {
                    self.workspace.error = error.to_string();
                    return true;
                }
            };
        self.workspace.image = None;
        self.workspace.lines.clear();
        self.workspace.markdown.clear();
        self.workspace.markdown_ranges.clear();
        self.workspace.markdown_headings.clear();
        match preview.content {
            arco_proto::rpc::FilePreviewContent::Text { text, language, .. } => {
                self.workspace.lines = text.lines().map(str::to_owned).collect();
                self.workspace
                    .code
                    .source(&text, language.as_deref().unwrap_or(""));
                if language.as_deref() == Some("markdown") {
                    (self.workspace.markdown, self.workspace.markdown_ranges) =
                        crate::document::markdown_with_ranges(&text);
                    self.workspace.markdown_headings =
                        markdown_headings(&self.workspace.lines, &self.workspace.markdown_ranges);
                }
            }
            arco_proto::rpc::FilePreviewContent::Image {
                mime_type, base64, ..
            } => {
                self.workspace.image = Some(Rc::new(RefCell::new(Picture::Encoded {
                    mime: mime_type,
                    data: base64,
                })));
            }
            arco_proto::rpc::FilePreviewContent::Unsupported { .. } => {}
        }
        false
    }

    fn review_reply(&mut self, mut value: Value) {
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
        self.workspace.unexpanded_rows = None;
        self.workspace.code = Default::default();
        if self.workspace.selection.is_some()
            && self.workspace.review["snapshot"].is_string()
            && self.workspace.review["snapshot"] != value["snapshot"]
        {
            self.workspace.note_blocked = true;
        }
        self.workspace.review = value;
        self.workspace.index_gaps();
    }
    pub(crate) fn workspace_note_reply(
        &mut self,
        generation: u64,
        text: String,
        selection: (String, u32, u32),
        value: Value,
    ) {
        if generation != self.workspace.detail_revision {
            return;
        }
        let target = match &self.workspace.detail {
            Detail::WorktreeReview | Detail::CommitDiff(_) => &mut self.workspace.review,
            Detail::File { .. } => &mut self.workspace.file["review"],
            _ => return,
        };
        if let Some(notes) = target["notes"].as_array_mut()
            && !notes.iter().any(|note| note["id"] == value["id"])
        {
            notes.push(value);
        }
        self.workspace.note_marks.rebuild(target);
        self.workspace.note_attempt = None;
        let next = self.workspace.after_save.take();
        if self.workspace.note == text && self.workspace.selection.as_ref() == Some(&selection) {
            self.workspace.note.clear();
            // A newer snapshot cannot safely reuse an old line number.
            self.workspace.selection = next.filter(|_| !self.workspace.note_blocked);
            self.workspace.note_anchor = None;
        }
    }
    pub(super) fn note_pending(&self) -> bool {
        self.product.pending.values().any(|pending|matches!(pending,Pending::Workspace(WorkspaceRequest::ReviewNote { generation,.. }) if *generation==self.workspace.detail_revision))
    }
    pub(super) fn save_note(&mut self) {
        if self.note_pending()
            || self.workspace.note_blocked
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
        let context_line = match side.as_str() {
            "old" => Some(("oldLine", "newLine")),
            "new" => Some(("newLine", "oldLine")),
            _ => None,
        }
        .and_then(|(field, other)| {
            review["rows"].as_array()?.iter().find(|row| {
                row["kind"] == "context" && row[field].as_u64() == Some(start.min(end) as u64)
            })?[other]
                .as_u64()
        });
        let text = self.workspace.note.clone();
        let mut params = json!({"cwd":self.workspace.cwd,"path":self.workspace.path,"oldPath":self.workspace.old_path,"snapshot":snapshot,"side":side,"startLine":start.min(end),"endLine":start.max(end),"contextLine":context_line,"text":text,"commit":self.workspace.detail.commit_id()});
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
