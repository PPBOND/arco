//! The pictures that a conversation names or embeds. Each is read in about the size it is shown at:
//! a gallery of thumbnails costs kilobytes instead of whole pictures, which matters most when the
//! conversation runs on another computer. The viewer reads the picture itself.

use crate::document::{LocalFile, Picture};
use arco_proto::rpc::FilePreviewContent;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    time::{Duration, Instant},
};

const WIDTH: f32 = 38.;
pub(crate) const HEIGHT: f32 = 26.;
/// The largest picture in a reply, in logical pixels.
pub(crate) const REPLY: (f32, f32) = (600., 400.);

/// Where a picture comes from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    /// A file that a tool call names.
    Tool(String),
    /// A file that a reply shows.
    Reply(String),
    /// An image that an item of a conversation embeds, which its page left out.
    Embedded {
        thread: String,
        ordinal: u64,
        index: u32,
    },
}

/// How large a picture is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Size {
    Thumbnail,
    Attachment,
    Reply,
    /// The viewer, which zooms.
    Whole,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub cwd: String,
    pub source: Source,
    pub size: Size,
}

/// A picture for the viewer, or for the clipboard.
pub(crate) struct Opening {
    pub picture: Rc<RefCell<Picture>>,
    /// Set when `picture` is a smaller copy: what to read instead, and its width and height.
    pub whole: Option<(Key, (u32, u32))>,
    pub copy: bool,
}

impl From<Rc<RefCell<Picture>>> for Opening {
    fn from(picture: Rc<RefCell<Picture>>) -> Self {
        Self {
            picture,
            whole: None,
            copy: false,
        }
    }
}

/// What the reader does with a picture in the conversation.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Open,
    Copy,
}

pub(crate) enum Preview {
    /// Not a picture this window may read, or one too many: its link stands in for it.
    Link,
    /// Being read, with its width and height when it was shown before.
    Loading(Option<(u32, u32)>),
    Failed(String),
    Picture(Rc<RefCell<Picture>>),
}

const ENTRY_LIMIT: usize = 256;
const BUDGET: usize = 24 * 1024 * 1024;
/// Several small reads share a slow link's round trips. The host scales two at a time.
const READS: usize = 4;
/// A file can change while its conversation stays open.
const FRESH: Duration = Duration::from_secs(30);
/// Reading again from another computer costs the whole transfer.
const FRESH_REMOTE: Duration = Duration::from_secs(600);

struct Entry {
    picture: Option<Rc<RefCell<Picture>>>,
    /// Width and height of the picture itself, when this is a smaller copy.
    whole: Option<(u32, u32)>,
    /// Tells whether another read brought the same bytes.
    stamp: u64,
    reason: String,
    bytes: usize,
    expires: Instant,
    used: u64,
    retry: Option<u8>,
}

#[derive(Default)]
pub(crate) struct Images {
    cache: HashMap<Key, Entry>,
    active: HashMap<Key, u8>,
    wanted: Vec<(Key, u8)>,
    seen: HashSet<Key>,
    visible: HashSet<Key>,
    previous: HashSet<Key>,
    /// How large evicted pictures were, so that one scrolled back to keeps its place.
    sizes: HashMap<Key, (u32, u32)>,
    online: bool,
    remote: bool,
    sharp: bool,
    clock: u64,
    bytes: usize,
}

impl Images {
    /// `remote` when the conversation runs on another computer. `scale` is the window's.
    pub(crate) fn begin(&mut self, online: bool, remote: bool, scale: f32) {
        self.wanted.clear();
        self.seen.clear();
        std::mem::swap(&mut self.previous, &mut self.visible);
        self.visible.clear();
        self.online = online;
        self.remote = remote;
        self.sharp = scale > 2.;
    }

    /// A picture in a reply.
    pub(crate) fn reply(&mut self, cwd: &str, href: &str) -> (Preview, Option<Key>) {
        let Some(path) = local_path(cwd, href) else {
            return (Preview::Link, None);
        };
        let key = Key {
            cwd: cwd.to_owned(),
            source: Source::Reply(path),
            size: Size::Reply,
        };
        (self.look(&key), Some(key))
    }

    /// A picture in the size of `key`, asked for when it is missing or old.
    pub(crate) fn look(&mut self, key: &Key) -> Preview {
        if !self.visible.contains(key) {
            if self.visible.len() >= ENTRY_LIMIT {
                return Preview::Link;
            }
            self.visible.insert(key.clone());
        }
        self.clock += 1;
        let Some(entry) = self.cache.get_mut(key) else {
            self.want(key, 0);
            return Preview::Loading(self.sizes.get(key).copied());
        };
        entry.used = self.clock;
        let due = entry.expires <= Instant::now();
        if let Some(picture) = &entry.picture {
            let picture = picture.clone();
            // It stays on show while it is read again, and only once it comes back into view.
            if due && !self.previous.contains(key) {
                self.want(key, 0);
            }
            return Preview::Picture(picture);
        }
        let retry = entry.retry;
        let failed = Preview::Failed(entry.reason.clone());
        if due {
            self.want(key, retry.unwrap_or(0));
        }
        if retry.is_some() {
            Preview::Loading(None)
        } else {
            failed
        }
    }

    fn want(&mut self, key: &Key, attempt: u8) {
        if self.online
            && !self.active.contains_key(key)
            && self.wanted.len() < ENTRY_LIMIT
            && self.seen.insert(key.clone())
        {
            self.wanted.push((key.clone(), attempt));
        }
    }

    /// What the viewer opens for a picture shown in the size of `key`.
    pub(crate) fn opening(&self, key: &Key, picture: Rc<RefCell<Picture>>, act: Act) -> Opening {
        let whole = self.cache.get(key).and_then(|entry| {
            let whole = Key {
                size: Size::Whole,
                ..key.clone()
            };
            Some((whole, entry.whole?))
        });
        Opening {
            picture,
            whole,
            copy: act == Act::Copy,
        }
    }

    /// The picture itself for the viewer. A file on this computer opens from the disk, without the
    /// limits on what crosses to the window.
    pub(crate) fn whole(&mut self, key: &Key) -> Preview {
        let path = match &key.source {
            Source::Tool(path) | Source::Reply(path) if !self.remote => path.clone(),
            _ => return self.look(key),
        };
        let file = LocalFile {
            cwd: key.cwd.clone(),
            path,
            named_by_tool: matches!(key.source, Source::Tool(_)),
        };
        Preview::Picture(Rc::new(RefCell::new(Picture::File(file, None))))
    }

    /// Forgets a failed read, so that the picture is asked for again.
    pub(crate) fn retry(&mut self, key: &Key) {
        if self
            .cache
            .get(key)
            .is_some_and(|entry| entry.picture.is_none())
        {
            self.cache.remove(key);
        }
    }

    /// The longest side to ask for, in pixels. A picture that stays on this computer comes as it
    /// is, except for a thumbnail: hundreds of whole pictures would not fit in memory.
    fn edge(&self, size: Size) -> Option<u32> {
        let (thumbnail, attachment, reply) = if self.sharp {
            (256, 720, 1920)
        } else {
            (192, 480, 1280)
        };
        match size {
            Size::Thumbnail => Some(thumbnail),
            _ if !self.remote => None,
            Size::Attachment => Some(attachment),
            Size::Reply => Some(reply),
            Size::Whole => Some(4096),
        }
    }

    /// The RPC that reads `key`.
    pub(crate) fn request(&self, key: &Key) -> (&'static str, Value) {
        let edge = self.edge(key.size);
        let (method, mut params) = match &key.source {
            // Only the desktop's own window reads whatever file a reply names.
            Source::Reply(path) if !self.remote => (
                "workspace.inlineImage",
                json!({"cwd": key.cwd, "path": path}),
            ),
            Source::Tool(path) | Source::Reply(path) => {
                ("workspace.readFile", json!({"cwd": key.cwd, "path": path}))
            }
            Source::Embedded {
                thread,
                ordinal,
                index,
            } => (
                "threads.readImage",
                json!({"threadId": thread, "ordinal": ordinal, "index": index}),
            ),
        };
        if let Some(edge) = edge {
            params["edge"] = json!(edge);
        }
        (method, params)
    }

    pub(crate) fn requests(&mut self) -> Vec<Key> {
        self.prune();
        // The viewer covers everything else.
        self.wanted.sort_by_key(|(key, _)| key.size != Size::Whole);
        let free = READS.saturating_sub(self.active.len());
        let mut requests = Vec::new();
        for (key, attempt) in self.wanted.drain(..).take(free) {
            self.active.insert(key.clone(), attempt);
            requests.push(key);
        }
        requests
    }

    pub(crate) fn finish(&mut self, key: Key, result: Option<FilePreviewContent>) {
        if self.active.remove(&key).is_none() {
            return;
        }
        let expires = Instant::now() + if self.remote { FRESH_REMOTE } else { FRESH };
        let mut entry = Entry {
            picture: None,
            whole: None,
            stamp: 0,
            reason: String::new(),
            bytes: 0,
            expires,
            used: self.clock,
            retry: None,
        };
        match result {
            Some(FilePreviewContent::Image {
                mime_type,
                base64,
                full_size,
            }) if base64.len() <= 6 * 1024 * 1024 => {
                let mut hasher = DefaultHasher::new();
                base64.hash(&mut hasher);
                entry.stamp = hasher.finish();
                // The same bytes again. Decoding them would make the picture flash.
                if let Some(shown) = self.cache.get_mut(&key)
                    && shown.picture.is_some()
                    && shown.stamp == entry.stamp
                {
                    shown.expires = expires;
                    return;
                }
                entry.whole = full_size;
                entry.bytes = base64.len();
                entry.picture = Some(Rc::new(RefCell::new(Picture::Encoded {
                    mime: mime_type,
                    data: base64,
                })));
            }
            Some(FilePreviewContent::Unsupported { reason }) => entry.reason = reason,
            _ => {}
        }
        self.store(key, entry);
    }

    #[cfg(test)]
    pub(crate) fn failed(&mut self, key: Key, transient: bool) {
        self.read_error(key, transient, String::new());
    }

    pub(crate) fn read_error(&mut self, key: Key, transient: bool, message: String) {
        let Some(attempt) = self.active.remove(&key) else {
            return;
        };
        // A picture on show outlives a failed look at a newer one.
        if let Some(shown) = self.cache.get_mut(&key)
            && shown.picture.is_some()
        {
            shown.expires = Instant::now() + FRESH;
            return;
        }
        let retry = (transient && attempt == 0).then_some(1);
        let wait = if retry.is_some() {
            Duration::from_millis(200)
        } else {
            FRESH
        };
        let entry = Entry {
            picture: None,
            whole: None,
            stamp: 0,
            reason: message,
            bytes: 0,
            expires: Instant::now() + wait,
            used: self.clock,
            retry,
        };
        self.store(key, entry);
    }

    fn store(&mut self, key: Key, entry: Entry) {
        self.cache.insert(key, entry);
        self.prune();
    }

    pub(crate) fn retry_after(&self) -> Option<Duration> {
        if !self.online || self.active.len() >= READS {
            return None;
        }
        self.visible
            .iter()
            .filter_map(|key| self.cache.get(key))
            .filter(|entry| entry.retry.is_some())
            .map(|entry| {
                entry
                    .expires
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1))
            })
            .min()
    }

    fn prune(&mut self) {
        if self.cache.is_empty() {
            return;
        }
        let now = Instant::now();
        let visible = &self.visible;
        self.cache.retain(|key, entry| {
            entry.picture.is_some() || entry.expires > now || visible.contains(key)
        });
        self.bytes = 0;
        for entry in self.cache.values_mut() {
            entry.bytes = entry
                .picture
                .as_ref()
                .map_or(0, |picture| picture.borrow().memory_usage());
            self.bytes = self.bytes.saturating_add(entry.bytes);
        }
        // Decoding can change a picture's size between passes, but the
        // normal in-budget case needs neither cloned paths nor an LRU sort.
        if self.cache.len() <= ENTRY_LIMIT && self.bytes <= BUDGET {
            return;
        }
        // A visible original can exceed the budget by itself. Do not allocate
        // and sort its path every frame. Keep the hard entry limit as well.
        let mut oldest: Vec<_> = self
            .cache
            .iter()
            .filter(|(key, _)| self.cache.len() > ENTRY_LIMIT || !self.visible.contains(*key))
            .map(|(key, entry)| (self.visible.contains(key), entry.used, key.clone()))
            .collect();
        oldest.sort_unstable_by_key(|(visible, used, _)| (*visible, *used));
        for (visible, _, key) in oldest {
            if self.cache.len() <= ENTRY_LIMIT && (self.bytes <= BUDGET || visible) {
                break;
            }
            let entry = self.cache.remove(&key).unwrap();
            self.bytes -= entry.bytes;
            self.remember_size(key, &entry);
        }
    }

    fn remember_size(&mut self, key: Key, entry: &Entry) {
        const SIZES: usize = 1024;
        let shown = || entry.picture.as_ref()?.borrow().size();
        let framed = matches!(key.size, Size::Reply | Size::Attachment);
        if let Some(size) = entry.whole.or_else(shown).filter(|_| framed) {
            if self.sizes.len() >= SIZES {
                self.sizes.clear();
            }
            self.sizes.insert(key, size);
        }
    }

    pub(crate) fn hidden(&mut self) {
        self.visible.clear();
        self.previous.clear();
        self.prune();
    }
}

/// A picture's tile beside a row of steps, which opens it.
pub(crate) fn thumbnail(
    ui: &mut cpui::Ui<'_>,
    picture: &RefCell<Picture>,
    label: &str,
) -> Option<Act> {
    let bitmap = tile_bitmap(ui, picture)?;
    let (act, tile) = tile(ui).children_with_response(|ui| {
        fill_tile(ui, &bitmap, |ui, (w, h)| {
            let target = ui
                .image(&bitmap)
                .size(w, h)
                .button(crate::assets::t("native.previewImage"))
                .response();
            crate::image_viewer::picture_act(ui, &target)
        })
    });
    ui.tooltip(&tile, label);
    act.or_else(|| tile.clicked().then_some(Act::Open))
}

/// The same tile inside a row that opens the picture itself.
pub(crate) fn still_thumbnail(ui: &mut cpui::Ui<'_>, picture: &RefCell<Picture>) {
    if let Some(bitmap) = tile_bitmap(ui, picture) {
        tile(ui).children(|ui| {
            fill_tile(ui, &bitmap, |ui, (w, h)| {
                ui.image(&bitmap).size(w, h);
            });
        });
    }
}

/// The picture for a tile, or an empty tile in its place.
fn tile_bitmap(ui: &mut cpui::Ui<'_>, picture: &RefCell<Picture>) -> Option<cpui::Bitmap> {
    let frame = picture.borrow_mut().frame(Instant::now(), ui.waker());
    if let Some((bitmap, delay)) = frame {
        if let Some(delay) = delay {
            ui.request_repaint_after(delay);
        }
        return Some(bitmap);
    }
    let state = picture.borrow();
    if let Some(retry) = state.retry() {
        ui.request_repaint_after(retry);
    }
    if state.loading() {
        blank_tile(ui);
    } else {
        broken_tile(ui);
    }
    None
}

/// Draws the middle of a picture so that it fills the tile. A long screenshot would be a line in it
/// otherwise.
fn fill_tile<R>(
    ui: &mut cpui::Ui<'_>,
    bitmap: &cpui::Bitmap,
    draw: impl FnOnce(&mut cpui::Ui<'_>, (f32, f32)) -> R,
) -> R {
    let (w, h) = bitmap.size();
    let (w, h) = (w.max(1) as f32, h.max(1) as f32);
    let fill = (WIDTH / w).max(HEIGHT / h);
    let (w, h) = (w * fill, h * fill);
    ui.column()
        .absolute()
        .left((WIDTH - w) / 2.)
        .top((HEIGHT - h) / 2.)
        .children(|ui| draw(ui, (w, h)))
}

fn tile<'u, 'a>(ui: &'u mut cpui::Ui<'a>) -> cpui::Container<'u, 'a> {
    let theme = ui.theme();
    ui.column()
        .w(WIDTH)
        .h(HEIGHT)
        .bg(theme.muted)
        .border(1, theme.border)
        .rounded(5)
        .overflow_hidden()
        .items_center()
        .justify_center()
}

/// Stands in for a picture that is being read. A spinner in each tile of a gallery would say that
/// the conversation is still busy.
pub(crate) fn blank_tile(ui: &mut cpui::Ui<'_>) {
    tile(ui).children(|_| {});
}

fn broken_tile(ui: &mut cpui::Ui<'_>) {
    let ink = ui.theme().muted_foreground.alpha(0.6);
    let ((), tile) = tile(ui).children_with_response(|ui| {
        let icon = crate::assets::icon_color_at(ui, "image", false, ink, 13.);
        ui.image(&icon).size(13, 13);
    });
    ui.tooltip(&tile, crate::assets::t("native.imageUnavailable"));
}

/// Where the picture of an image tool is: a file, or in the call itself, which its page left out.
pub(crate) fn tool_source(
    call: &arco_proto::ToolCall,
    thread: &str,
    ordinal: u64,
) -> Option<Source> {
    let Some(location) = call.locations.first() else {
        let left_out = matches!(
            call.content.as_slice(),
            [arco_proto::ToolContent::Image { data, .. }] if data.is_empty()
        );
        return left_out.then(|| Source::Embedded {
            thread: thread.to_owned(),
            ordinal,
            index: 0,
        });
    };
    let path = location.path.as_str();
    let url = path
        .get(..5)
        .is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
    let path = if url {
        tool_file_url(path)?
    } else {
        path.to_owned()
    };
    tool_path(&path).then_some(Source::Tool(path))
}

pub(crate) fn decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digit = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
            out.push(digit(*bytes.get(at + 1)?)? * 16 + digit(*bytes.get(at + 2)?)?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}
pub(crate) fn local_path(cwd: &str, href: &str) -> Option<String> {
    if href.len() > 4096 {
        return None;
    }
    let root = cwd.replace('\\', "/");
    let root = root
        .strip_prefix("//?/")
        .unwrap_or(&root)
        .trim_end_matches('/');
    let raw = href.split(['#', '?']).next()?.trim();
    let raw = if raw.to_ascii_lowercase().starts_with("file:") {
        let url = reqwest::Url::parse(raw).ok()?;
        if url.host_str().is_some_and(|host| !host.is_empty()) {
            return None;
        }
        decode(url.path())?
    } else {
        decode(raw)?
    };
    let raw = raw.replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    if raw.starts_with("//") || raw.chars().any(char::is_control) {
        return None;
    }
    let drive = |s: &str| {
        s.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && s.as_bytes().get(1..3) == Some(b":/")
    };
    let windows = drive(root);
    let raw = raw.strip_prefix('/').filter(|s| drive(s)).unwrap_or(raw);
    if raw.contains(':') && (!drive(raw) || raw[2..].contains(':')) {
        return None;
    }
    if !candidate(href) {
        return None;
    }
    if !drive(raw)
        && !raw.starts_with('/')
        && !raw.starts_with("~/")
        && (!windows && !root.starts_with('/') || root.starts_with("//"))
    {
        return None;
    }
    let prefix = format!("{root}/");
    let inside = if windows {
        raw.get(..prefix.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(&prefix))
    } else {
        raw.starts_with(&prefix)
    };
    if (!inside || root.is_empty()) && (drive(raw) || raw.starts_with('/')) {
        return Some(raw.to_owned());
    }
    let raw = if inside { &raw[prefix.len()..] } else { raw };
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            "" | "." => {}
            other => parts.push(other),
        }
    }
    let path = parts.join("/");
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp").then_some(path)
}

/// Only adapter tools use the general file preview route. Markdown uses
/// the desktop-only raster reader.
pub(crate) fn is_image_tool(call: &arco_proto::ToolCall) -> bool {
    matches!(call.name.as_deref(), Some("imageGeneration" | "imageView"))
        || call.kind == arco_proto::ToolKind::Read
            && call.title == "View image"
            && !call.locations.is_empty()
}

// Tool locations can be absolute, including on a host with a different OS.
fn tool_file_url(path: &str) -> Option<String> {
    let url = reqwest::Url::parse(path).ok()?;
    if url.scheme() != "file" || url.host_str().is_some() {
        return None;
    }
    let mut path = decode(url.path())?.replace('\\', "/");
    if path.starts_with('/') && path.as_bytes().get(2..4) == Some(b":/") {
        path.remove(0);
    }
    tool_path(&path).then_some(path)
}

fn tool_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if path.len() > 4096
        || path.chars().any(char::is_control)
        || path.starts_with('\\')
        || path.starts_with("//")
        || path.split(['/', '\\']).any(|s| s == "..")
        || path.contains(['?', '#'])
    {
        return false;
    }
    if path.contains(':')
        && !(bytes[0].is_ascii_alphabetic()
            && bytes.get(1) == Some(&b':')
            && matches!(bytes.get(2), Some(b'/' | b'\\'))
            && !path[2..].contains(':'))
    {
        return false;
    }
    candidate(path)
}

pub(crate) fn candidate(href: &str) -> bool {
    let raw = href.split(['#', '?']).next().unwrap_or("");
    if raw.starts_with("//") {
        return false;
    }
    if let Some((scheme, _)) = raw.split_once(':')
        && scheme.len() != 1
        && !scheme.eq_ignore_ascii_case("file")
    {
        return false;
    }
    decode(raw)
        .and_then(|path| path.rsplit('.').next().map(str::to_ascii_lowercase))
        .is_some_and(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
}

#[path = "inline_images/tests.rs"]
#[cfg(test)]
mod tests;
