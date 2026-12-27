//! Prepares the file shown in the preview, and keeps the last few for a return to them.
use super::{
    BLAME_PREFETCH_DELAY, Block, Conversation, Detail, Picture, Rc, RefCell, Ui, Value, Workspace,
    json, markdown_headings, spare_cores,
};
use crate::document::{PreparedImage, localize, markdown_with_ranges, prepare_with_ranges};
use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};
use std::{
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// Shorter documents are prepared with their reply, as a timeline does with final messages.
const BACKGROUND_BYTES: usize = 4096;
const BUSY_RETRY: Duration = Duration::from_millis(50);
pub(super) const RECENT_FILES: usize = 3;
/// Estimated memory of all remembered files: two ordinary ones of the core's 256 KiB limit. A
/// small file of empty lines can need far more than its text.
const RECENT_BYTES: usize = 8 * 1024 * 1024;
// The request and reply grow by these JSON fields plus the fingerprint itself.
const CONFIRMATION_BYTES: usize = r#","knownSnapshot":"","textOmitted":true"#.len();

/// A text as the reader draws it. All of it comes from the same bytes, so that a rendered row
/// always has its own source lines and anchor.
pub(super) struct Document<I = Rc<RefCell<Picture>>> {
    lines: Vec<String>,
    blocks: Vec<Block<I>>,
    ranges: Vec<(u32, u32)>,
    headings: Vec<(String, usize)>,
}

impl Document {
    /// An estimate from what grows with the text: its copies and highlighted runs, and an entry
    /// for each line and block. Pictures are not part of a document, only their paths.
    fn weight(&self, text: usize) -> usize {
        text * 8 + self.lines.len() * 192 + self.blocks.len() * 256
    }
}

impl<I> Document<I> {
    fn markdown(text: &str, (blocks, ranges): (Vec<Block<I>>, Vec<(u32, u32)>)) -> Self {
        let lines: Vec<_> = text.lines().map(str::to_owned).collect();
        let headings = markdown_headings(&lines, &ranges);
        Self {
            lines,
            blocks,
            ranges,
            headings,
        }
    }
}

enum Shown {
    Markdown(Document),
    Source(String, Option<String>),
    Image(Rc<RefCell<Picture>>),
    Unsupported,
}

/// A reply whose Markdown is still being prepared. The view keeps what it shows until then.
pub(super) struct Preparing {
    value: Value,
    text: Arc<String>,
    ready: Option<mpsc::Receiver<Document<PreparedImage>>>,
}

/// Wakes the window when the work ends, also when it fails.
struct Wake(cpui::Waker);
impl Drop for Wake {
    fn drop(&mut self) {
        self.0.wake();
    }
}

impl Preparing {
    /// Returns false while the workers have too much to do.
    fn start(&mut self, waker: cpui::Waker) -> bool {
        let (send, ready) = mpsc::channel();
        // Another file or a newer reply drops the text, and the worker then skips it.
        let text = Arc::downgrade(&self.text);
        let started = crate::history_load::background(move || {
            // Declared first, so that the result is there or its sender gone before the wake.
            let _wake = Wake(waker);
            let send = send;
            if let Some(text) = text.upgrade() {
                let _ = send.send(Document::markdown(&text, prepare_with_ranges(&text)));
            }
        })
        .is_ok();
        if started {
            self.ready = Some(ready);
        }
        started
    }
}

/// A file the user left, moved here whole. The core confirms it on return, so it only fills the
/// time until then. The workspace starts empty for another folder, and each computer has its own.
pub(super) struct RecentFile {
    cwd: String,
    path: String,
    weight: usize,
    file: Value,
    document: Document,
    code: Option<crate::code_view::CodeView>,
}

impl Workspace {
    pub(super) fn cache_file(&mut self) {
        // A pending refresh or a newer reply says that this text is out of date.
        #[cfg(windows)]
        if self.refresh_detail {
            return;
        }
        if self.preparing.is_some()
            || self.file_outdated
            || !matches!(self.detail, Detail::File { .. })
            // The source list borrows the lines while it draws, also when a click in it leaves.
            || self.lines.is_empty()
        {
            return;
        }
        let Some(text) = self.file["content"]["text"].as_str().map(str::len) else {
            return;
        };
        let document = Document {
            lines: std::mem::take(&mut self.lines),
            blocks: std::mem::take(&mut self.markdown),
            ranges: std::mem::take(&mut self.markdown_ranges),
            headings: std::mem::take(&mut self.markdown_headings),
        };
        let weight = document.weight(text);
        if weight > RECENT_BYTES {
            return;
        }
        let code = (!self.code_pending).then(|| {
            self.code.source.pause();
            std::mem::take(&mut self.code)
        });
        self.forget_current_file();
        self.recent_files.push(RecentFile {
            cwd: self.cwd.clone(),
            path: self.path.clone(),
            weight,
            file: self.file.take(),
            document,
            code,
        });
        let weigh = |files: &[RecentFile]| files.iter().map(|file| file.weight).sum::<usize>();
        while self.recent_files.len() > RECENT_FILES || weigh(&self.recent_files) > RECENT_BYTES {
            self.recent_files.remove(0);
        }
    }

    pub(super) fn forget_current_file(&mut self) {
        self.recent_files
            .retain(|file| file.cwd != self.cwd || file.path != self.path);
    }

    /// Shows the file as the user left it, until the core has read it again.
    pub(super) fn restore_file(&mut self) {
        let Some(at) = self
            .recent_files
            .iter()
            .position(|file| file.cwd == self.cwd && file.path == self.path)
        else {
            return;
        };
        let recent = self.recent_files.remove(at);
        self.file = recent.file;
        self.set_document(recent.document);
        self.code_pending = recent.code.is_none();
        self.code = recent.code.unwrap_or_default();
        self.note_marks.rebuild(&self.file["review"]);
        self.file_unconfirmed = true;
    }

    /// A failed read is newer than a reply still being prepared, and than the text on show.
    pub(crate) fn file_failed(&mut self) {
        self.preparing = None;
        self.file_outdated = true;
        if std::mem::take(&mut self.file_unconfirmed) {
            self.block_note();
            self.file = Value::Null;
            self.clear_content();
            self.note_marks = Default::default();
        }
    }

    /// Whether the text on show may differ from what the core read last. A comment can be
    /// written then, but not saved.
    pub(super) fn file_unsettled(&self) -> bool {
        self.file_unconfirmed || self.preparing.is_some()
    }

    fn set_file_metadata(&mut self, mut value: Value) {
        let redirected = self.file["resolvedPath"] != value["resolvedPath"];
        if self.file["review"]["snapshot"].is_string()
            && (redirected || self.file["review"]["snapshot"] != value["review"]["snapshot"])
        {
            self.block_note();
            self.content_revision += 1;
        }
        if redirected {
            self.saved_notes = 0;
        }
        let previous = &self.file["review"];
        if self.saved_notes != 0 {
            super::responses::merge_saved_notes(
                previous,
                &mut value["review"],
                &mut self.saved_notes,
            );
        }
        let review = &value["review"];
        if previous != review {
            self.note_marks.rebuild(review);
        }
        self.file = value;
        self.restore_note();
    }

    pub(super) fn clear_content(&mut self) {
        self.content_revision += 1;
        self.image = None;
        self.lines.clear();
        self.code = Default::default();
        self.code_pending = false;
        self.markdown.clear();
        self.markdown_ranges.clear();
        self.markdown_headings.clear();
    }

    fn set_document(&mut self, document: Document) {
        self.lines = document.lines;
        self.markdown = document.blocks;
        self.markdown_ranges = document.ranges;
        self.markdown_headings = document.headings;
    }

    /// Markdown opens rendered, so its source is highlighted only once it is drawn.
    pub(super) fn prepare_source(&mut self) {
        if std::mem::take(&mut self.code_pending) {
            let content = &self.file["content"];
            self.code.source(
                content["text"].as_str().unwrap_or(""),
                content["language"].as_str().unwrap_or(""),
            );
        }
    }

    fn shows_content_of(&self, value: &Value) -> bool {
        let shown = &self.file["content"];
        shown.is_object() && *shown == value["content"]
    }

    fn known_file_snapshot(&self) -> Option<&str> {
        let content = &self.file["content"];
        if self.file["path"] != self.path || content["kind"] != "text" {
            return None;
        }
        let text = content["text"].as_str()?;
        let snapshot = self.file["review"]["snapshot"].as_str()?;
        (!snapshot.is_empty() && text.len() > snapshot.len() + CONFIRMATION_BYTES)
            .then_some(snapshot)
    }

    #[cfg(windows)]
    fn watched_root(&self) -> &str {
        self.status["root"].as_str().unwrap_or(&self.cwd)
    }

    /// Whether `changed` can alter the file or the comparison shown.
    #[cfg(windows)]
    pub(super) fn detail_touched(&self, changed: &crate::workspace_watch::Changed) -> bool {
        let root = self.watched_root();
        match &self.detail {
            // The text of a file does not depend on the repository. Who wrote its lines does.
            Detail::File { blame } => {
                *blame && changed.repository()
                    || file_touched(changed, root, &self.cwd, &self.path, &self.file)
            }
            Detail::WorktreeReview => {
                changed.repository()
                    || std::iter::once(&self.path)
                        .chain(&self.old_path)
                        .any(|path| changed.touches(root, &crate::review::path(root, path)))
            }
            _ => false,
        }
    }

    #[cfg(windows)]
    pub(super) fn forget_touched(&mut self, changed: &crate::workspace_watch::Changed) {
        let mut recent = std::mem::take(&mut self.recent_files);
        let root = self.watched_root();
        recent.retain(|file| !file_touched(changed, root, &file.cwd, &file.path, &file.file));
        self.recent_files = recent;
    }
}

/// A file counts under the name it was opened by and, behind a link, where it is.
#[cfg(windows)]
fn file_touched(
    changed: &crate::workspace_watch::Changed,
    root: &str,
    cwd: &str,
    path: &str,
    file: &Value,
) -> bool {
    std::iter::once(path)
        .chain(file["resolvedPath"].as_str())
        .any(|path| changed.touches(root, &crate::review::path(cwd, path)))
}

impl Conversation {
    /// A computer has its own pane, but an account change can reuse the pane and its folder.
    pub(super) fn sync_preview_owner(&mut self) -> bool {
        let agent = self
            .product
            .thread
            .as_ref()
            .map_or(&self.product.agent, |t| &t.agent_id);
        // The panel checks this every frame. Only search again if the agent moved.
        let agents = &self.product.agents;
        let index = &mut self.workspace.preview_agent_index;
        if !agent.is_empty() && agents.get(*index).is_none_or(|a| a.id != *agent) {
            *index = agents
                .iter()
                .position(|a| a.id == *agent)
                .unwrap_or(agents.len());
        }
        let auth = agents
            .get(*index)
            .filter(|a| a.id == *agent)
            .map(|a| &a.auth);
        let account = auth.and_then(|a| a.account.as_deref());
        let email = auth.and_then(|a| a.email.as_deref());
        let (previous, label, address) = &self.workspace.preview_owner;
        let same_thread = self.workspace.preview_thread == self.selected;
        if same_thread
            && previous == agent
            && label.as_deref() == account
            && address.as_deref() == email
        {
            return true;
        }
        // A conversation can first identify its agent after the file has already opened.
        let first_agent = same_thread
            && previous.is_empty()
            && label.is_none()
            && address.is_none()
            && account.is_none()
            && email.is_none();
        self.workspace.preview_owner = (
            agent.clone(),
            account.map(str::to_owned),
            email.map(str::to_owned),
        );
        self.workspace.recent_files.clear();
        if first_agent && !self.workspace.file.is_null() && !self.workspace.file_unsettled() {
            self.workspace.file_outdated = true;
            return true;
        }
        if let Detail::File { blame } = self.workspace.detail {
            // Agent detection can finish before the requested line or heading loads.
            let line = self.workspace.note_jump.take();
            let heading = self.workspace.markdown_anchor.take();
            self.workspace.file_outdated = true;
            self.workspace
                .begin_detail(Detail::File { blame }, self.workspace.path.clone(), None);
            if same_thread {
                self.workspace.note_jump = line;
                self.workspace.markdown_anchor = heading;
            }
        } else if !same_thread {
            self.workspace.park_note();
        }
        self.workspace.preview_thread.clone_from(&self.selected);
        if !same_thread {
            self.workspace.restore_note();
        }
        false
    }

    pub(super) fn ensure_preview_owner(&mut self) -> bool {
        if self.sync_preview_owner() {
            return true;
        }
        self.request_file_preview();
        false
    }

    pub(super) fn request_file_preview(&mut self) {
        let workspace = &self.workspace;
        let mut params = json!({"cwd":workspace.cwd,"path":workspace.path});
        // A worker could replace the displayed text before the confirmation arrives.
        if workspace.preparing.is_none()
            && !workspace.file_outdated
            && let Some(snapshot) = workspace.known_file_snapshot()
        {
            params["knownSnapshot"] = Value::from(snapshot);
        }
        self.workspace_fetch("workspace.readFile", params, "workspace:file");
    }

    pub(super) fn install_preview(&mut self, mut value: Value) {
        if !self.ensure_preview_owner() {
            return;
        }
        if value["path"] != self.workspace.path
            || value["resolvedPath"].as_str().is_none_or(str::is_empty)
        {
            self.workspace.file_failed();
            self.workspace.error = "The file preview does not match the requested file.".into();
            return;
        }
        self.workspace.file_outdated = false;
        if let Some(review) = value.get_mut("review").and_then(Value::as_object_mut)
            && review.get("textOmitted") == Some(&Value::Bool(true))
        {
            review.remove("textOmitted");
            let workspace = &mut self.workspace;
            if value["content"]["kind"] != "text"
                || value["content"]["text"] != ""
                || workspace
                    .known_file_snapshot()
                    .is_none_or(|s| value["review"]["snapshot"] != s)
            {
                workspace.file_failed();
                workspace.error = "The file preview does not match the cached text.".into();
                return;
            }
            let shown = &mut workspace.file["content"];
            if shown["language"] == value["content"]["language"]
                && shown["truncated"] == value["content"]["truncated"]
            {
                value["content"]["text"] = shown["text"].take();
                self.keep_preview(value);
                return;
            }
            // A language change may start a Markdown worker. Keep the old view intact until then.
            value["content"]["text"] = shown["text"].clone();
        }
        if self.workspace.shows_content_of(&value) {
            self.keep_preview(value);
            return;
        }
        if let Some(preparing) = &mut self.workspace.preparing
            && preparing.value["content"] == value["content"]
        {
            preparing.value = value;
            return;
        }
        // Reading from the reference copies the text once and leaves the reply as it is.
        let result = <WorkspaceFileResult as serde::Deserialize>::deserialize(&value);
        let shown = match result.map(|result| result.content) {
            Ok(FilePreviewContent::Text { text, language, .. })
                if language.as_deref() == Some("markdown") =>
            {
                if text.len() >= BACKGROUND_BYTES {
                    self.workspace.preparing = Some(Preparing {
                        value,
                        text: Arc::new(text),
                        ready: None,
                    });
                    return;
                }
                Shown::Markdown(Document::markdown(&text, markdown_with_ranges(&text)))
            }
            Ok(FilePreviewContent::Text { text, language, .. }) => Shown::Source(text, language),
            Ok(FilePreviewContent::Image {
                mime_type, base64, ..
            }) => Shown::Image(Rc::new(RefCell::new(Picture::Encoded {
                mime: mime_type,
                data: base64,
            }))),
            Ok(FilePreviewContent::Unsupported { .. }) => Shown::Unsupported,
            Err(error) => {
                self.workspace.file_failed();
                self.workspace.error = error.to_string();
                return;
            }
        };
        self.show_file(value, shown);
    }

    /// The text on show is current. Notes and the place of the file can still differ.
    fn keep_preview(&mut self, value: Value) {
        self.workspace.preparing = None;
        let restored = std::mem::take(&mut self.workspace.file_unconfirmed);
        self.workspace.set_file_metadata(value);
        if self.workspace.detail == (Detail::File { blame: true }) {
            // HEAD can move without changing a single worktree byte.
            self.workspace.blame.reset();
            self.request_blame();
        } else if restored {
            self.schedule_blame();
        }
    }

    fn show_file(&mut self, value: Value, shown: Shown) {
        let workspace = &mut self.workspace;
        workspace.preparing = None;
        workspace.file_unconfirmed = false;
        workspace.blame.reset();
        workspace.clear_content();
        #[cfg(test)]
        {
            workspace.prepared += 1;
        }
        match shown {
            Shown::Markdown(document) => {
                workspace.set_document(document);
                workspace.code_pending = true;
            }
            Shown::Source(text, language) => {
                workspace.lines = text.lines().map(str::to_owned).collect();
                workspace
                    .code
                    .source(&text, language.as_deref().unwrap_or(""));
            }
            Shown::Image(picture) => workspace.image = Some(picture),
            Shown::Unsupported => {}
        }
        workspace.set_file_metadata(value);
        self.schedule_blame();
        if self.workspace.detail == (Detail::File { blame: true }) {
            if self.workspace.file["review"].is_object() {
                self.workspace.source = true;
                self.request_blame();
            } else {
                self.workspace.detail = Detail::File { blame: false };
            }
        }
    }

    fn schedule_blame(&mut self) {
        self.workspace.blame_prefetch = (self.workspace.detail == (Detail::File { blame: false })
            && self.workspace.file["review"].is_object()
            && !self.workspace.lines.is_empty()
            && spare_cores())
        .then(|| {
            (
                self.workspace.detail_revision,
                Instant::now() + BLAME_PREFETCH_DELAY,
            )
        });
    }

    /// Gives waiting Markdown to a worker and shows it once it is ready. The worker wakes the
    /// window, so nothing has to draw in the meantime.
    pub(crate) fn poll_preview(&mut self, ui: &mut Ui<'_>) {
        let Some(preparing) = &mut self.workspace.preparing else {
            return;
        };
        if preparing.ready.is_none() && !preparing.start(ui.waker()) {
            ui.request_repaint_after(BUSY_RETRY);
        }
        // Without workers the pool prepares it at once, so look right after the start too.
        match preparing.ready.as_ref().map(mpsc::Receiver::try_recv) {
            None | Some(Err(mpsc::TryRecvError::Empty)) => {}
            Some(result) => self.finish_preparing(result.ok()),
        }
    }

    fn finish_preparing(&mut self, document: Option<Document<PreparedImage>>) {
        if !self.ensure_preview_owner() {
            return;
        }
        let Some(preparing) = self.workspace.preparing.take() else {
            return;
        };
        let Some(document) = document else {
            self.workspace.file_failed();
            self.workspace.error = "The preview could not be prepared.".into();
            return;
        };
        let document = Document {
            lines: document.lines,
            blocks: document.blocks.into_iter().map(localize).collect(),
            ranges: document.ranges,
            headings: document.headings,
        };
        self.show_file(preparing.value, Shown::Markdown(document));
    }

    /// Waits for the worker, for tests that do not count frames.
    #[cfg(test)]
    pub(crate) fn finish_preview(&mut self) {
        let Some(preparing) = &mut self.workspace.preparing else {
            return;
        };
        while preparing.ready.is_none() && !preparing.start(cpui::Waker::new(|| {})) {
            std::thread::yield_now();
        }
        let document = preparing.ready.as_ref().unwrap().recv().ok();
        self.finish_preparing(document);
    }
}
