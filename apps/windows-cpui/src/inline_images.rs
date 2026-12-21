use crate::document::Picture;
use crate::work_projection::images::{Kind, Observation};
use arco_proto::rpc::FilePreviewContent;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) type Key = (String, String);

const WIDTH: f32 = 38.;
pub(crate) const HEIGHT: f32 = 26.;

pub(crate) fn thumbnail(ui: &mut cpui::Ui<'_>, picture: &RefCell<Picture>, label: &str) -> bool {
    let surface = ui.theme().muted;
    let (clicked, tile) = ui
        .column()
        .w(WIDTH)
        .h(HEIGHT)
        .bg(surface)
        .rounded(4)
        .overflow_hidden()
        .items_center()
        .justify_center()
        .children_with_response(|ui| crate::draw_picture(ui, picture, false, HEIGHT, Some(WIDTH)));
    ui.tooltip(&tile, label);
    clicked || tile.clicked() && !picture.borrow().loading()
}

fn pending(ui: &mut cpui::Ui<'_>) {
    ui.row()
        .w(WIDTH)
        .h(HEIGHT)
        .items_center()
        .justify_center()
        .children(|ui| {
            ui.spinner()
                .size(14.)
                .aria_label(crate::assets::t("common.loading"));
        });
}

pub(crate) enum Preview {
    Link,
    Placeholder,
    Picture(Rc<RefCell<Picture>>),
}
const ENTRY_LIMIT: usize = 64;
const BUDGET: usize = 12 * 1024 * 1024;
struct Entry {
    picture: Option<Rc<RefCell<Picture>>>,
    reason: Option<String>,
    bytes: usize,
    expires: Instant,
    used: u64,
    retry: Option<u8>,
}
#[derive(Default)]
pub(crate) struct Images {
    pub(crate) observed: Vec<Observation>,
    cache: HashMap<Key, Entry>,
    active: HashMap<Key, u8>,
    wanted: Vec<(Key, u8)>,
    seen: HashSet<Key>,
    visible: HashSet<Key>,
    tool_paths: HashSet<Key>,
    previous: HashSet<Key>,
    preferred: Option<Key>,
    online: bool,
    clock: u64,
    bytes: usize,
}
impl Images {
    pub(crate) fn original(&self, picture: &Rc<RefCell<Picture>>) -> Option<Picture> {
        let borrowed = picture.borrow();
        let Picture::Preview(preview, _) = &*borrowed else {
            return None;
        };
        let bitmap = &preview.bitmap;
        if !arco_core::workspace::may_be_reduced(bitmap.size()) {
            return None;
        }
        self.cache.iter().find_map(|(key, entry)| {
            Rc::ptr_eq(entry.picture.as_ref()?, picture)
                .then(|| Picture::Original(key.clone(), bitmap.clone()))
        })
    }

    pub(crate) fn begin(&mut self, online: bool) {
        self.observed.clear();
        self.wanted.clear();
        self.seen.clear();
        self.tool_paths.clear();
        std::mem::swap(&mut self.previous, &mut self.visible);
        self.visible.clear();
        self.online = online;
    }
    pub(crate) fn preview(&mut self, cwd: &str, href: &str) -> Preview {
        let Some(path) = local_path(cwd, href) else {
            return Preview::Link;
        };
        let key = (cwd.to_owned(), path);
        if !self.admit(&key) {
            return Preview::Link;
        }
        self.get_local(key)
            .map_or(Preview::Placeholder, Preview::Picture)
    }

    pub(crate) fn method(&self, key: &Key) -> &'static str {
        if self.tool_paths.contains(key) {
            "workspace.readFile"
        } else {
            "workspace.inlineImage"
        }
    }

    pub(crate) fn observe(&mut self, row: (u64, usize), kind: Kind, picture: &RefCell<Picture>) {
        let pic = picture.borrow();
        if !pic.loading() {
            self.observed.push(Observation {
                row,
                kind,
                signature: pic.signature(),
            });
        }
    }

    pub(crate) fn observe_reply(&mut self, row: (u64, usize), cwd: &str, path: &str) {
        let Some(path) = local_path(cwd, path) else {
            return;
        };
        if let Some(entry) = self.cache.get(&(cwd.into(), path)) {
            if let Some(picture) = entry.picture.clone() {
                self.observe(row, Kind::Reply, &picture);
            } else if entry.retry.is_none() {
                self.observed.push(Observation {
                    row,
                    kind: Kind::Reply,
                    signature: None,
                });
            }
        }
    }

    pub(crate) fn tool_row(
        &mut self,
        ui: &mut cpui::Ui<'_>,
        cwd: &str,
        call: &arco_proto::ToolCall,
        ordinal: u64,
    ) -> Option<Rc<RefCell<Picture>>> {
        use crate::assets;
        use arco_proto::ToolStatus;
        let path = call
            .locations
            .first()
            .map(|loc| loc.path.as_str())
            .unwrap_or_default();
        if matches!(call.status, ToolStatus::Pending | ToolStatus::InProgress) {
            pending(ui);
            return None;
        }
        let resolved;
        let path = if path
            .get(..5)
            .is_some_and(|s| s.eq_ignore_ascii_case("file:"))
        {
            resolved = tool_file_url(path);
            resolved.as_deref().unwrap_or_default()
        } else {
            path
        };
        if !tool_path(path) || call.status != ToolStatus::Completed {
            ui.text(assets::t("native.imageUnavailable"))
                .muted()
                .text_sm()
                .w(WIDTH)
                .truncate()
                .tooltip(assets::t("native.imageUnavailable"));
            return None;
        }
        let key = (cwd.to_owned(), path.to_owned());
        self.tool_paths.insert(key.clone());
        if !self.admit(&key) {
            if ui
                .button(assets::t("files.open"))
                .small()
                .ghost()
                .w(WIDTH)
                .truncate()
                .tooltip(path)
                .clicked()
            {
                self.preferred = Some(key);
                ui.request_repaint_after(Duration::ZERO);
            }
            return None;
        }
        let picture = self.get_local(key.clone());
        let failed = self
            .cache
            .get(&key)
            .is_some_and(|entry| entry.picture.is_none() && entry.retry.is_none());
        if let Some(pic) = &picture {
            let clicked = thumbnail(ui, pic, path);
            let kind = if call.name.as_deref() == Some("imageGeneration") {
                Kind::Generated
            } else {
                Kind::View
            };
            self.observe((ordinal, 0), kind, pic);
            return clicked.then(|| pic.clone());
        } else if failed || !self.online {
            let reason = self.cache.get(&key).and_then(|entry| entry.reason.clone());
            self.observed.push(Observation {
                row: (ordinal, 0),
                kind: Kind::View,
                signature: None,
            });
            let message = assets::t(if self.online {
                "native.imageUnavailable"
            } else {
                "native.reconnecting"
            });
            let message = reason.as_deref().filter(|_| self.online).unwrap_or(message);
            if ui
                .button(assets::t("common.retry"))
                .small()
                .ghost()
                .w(WIDTH)
                .truncate()
                .tooltip(format!("{message}\n{path}"))
                .disabled(!self.online)
                .clicked()
            {
                self.cache.remove(&key);
                ui.request_repaint_after(Duration::ZERO);
            }
        } else {
            pending(ui);
        }
        None
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, cwd: &str, path: &str) -> Option<Rc<RefCell<Picture>>> {
        match self.preview(cwd, path) {
            Preview::Picture(picture) => Some(picture),
            _ => None,
        }
    }

    fn admit(&mut self, key: &Key) -> bool {
        if self.visible.contains(key) {
            return true;
        }
        // Reserve a slot for a thumbnail explicitly opened beyond the automatic window.
        let reserve = self
            .preferred
            .as_ref()
            .is_some_and(|p| p != key && !self.visible.contains(p));
        if self.visible.len() >= ENTRY_LIMIT - usize::from(reserve) {
            return false;
        }
        self.visible.insert(key.clone());
        true
    }

    fn get_local(&mut self, key: Key) -> Option<Rc<RefCell<Picture>>> {
        self.clock += 1;
        let now = Instant::now();
        let retry = self
            .cache
            .get(&key)
            .filter(|entry| entry.expires <= now)
            .and_then(|entry| entry.retry);
        let attempt = retry.unwrap_or(0);
        if retry.is_none() {
            if self.cache.get(&key).is_some_and(|entry| {
                entry.expires <= now && (entry.picture.is_none() || !self.previous.contains(&key))
            }) {
                self.bytes -= self.cache.remove(&key).unwrap().bytes;
            }
            if let Some(entry) = self.cache.get_mut(&key) {
                entry.used = self.clock;
                return entry.picture.clone();
            }
        }
        if self.online
            && !self.active.contains_key(&key)
            && self.wanted.len() < ENTRY_LIMIT
            && self.seen.insert(key.clone())
        {
            self.wanted.push((key, attempt));
        }
        None
    }
    pub(crate) fn requests(&mut self) -> Vec<Key> {
        if self
            .preferred
            .as_ref()
            .is_some_and(|p| !self.tool_paths.contains(p))
        {
            self.preferred = None;
        }
        self.prune();
        let mut requests = Vec::new();
        for (key, attempt) in self
            .wanted
            .drain(..)
            .take(2usize.saturating_sub(self.active.len()))
        {
            if let Some(old) = self.cache.remove(&key) {
                self.bytes -= old.bytes;
            }
            self.active.insert(key.clone(), attempt);
            requests.push(key);
        }
        requests
    }
    pub(crate) fn finish(&mut self, key: Key, result: Option<FilePreviewContent>) {
        if self.active.remove(&key).is_none() {
            return;
        }
        let mut reason = None;
        let (picture, bytes) = match result {
            Some(FilePreviewContent::Image { mime_type, base64 })
                if base64.len() <= 6 * 1024 * 1024 =>
            {
                let bytes = base64.len();
                (
                    Some(Rc::new(RefCell::new(Picture::Encoded {
                        mime: mime_type,
                        data: base64,
                    }))),
                    bytes,
                )
            }
            Some(FilePreviewContent::Unsupported { reason: why }) => {
                reason = Some(why);
                (None, 0)
            }
            _ => (None, 0),
        };
        if let Some(old) = self.cache.remove(&key) {
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.cache.insert(
            key,
            Entry {
                picture,
                reason,
                bytes,
                expires: Instant::now() + Duration::from_secs(30),
                used: self.clock,
                retry: None,
            },
        );
        self.prune();
    }
    #[cfg(test)]
    pub(crate) fn failed(&mut self, key: Key, transient: bool) {
        self.read_error(key, transient, String::new());
    }
    pub(crate) fn read_error(&mut self, key: Key, transient: bool, message: String) {
        let Some(attempt) = self.active.remove(&key) else {
            return;
        };
        let retry = (transient && attempt == 0).then_some(1);
        self.cache.insert(
            key,
            Entry {
                picture: None,
                reason: (!message.is_empty()).then_some(message),
                bytes: 0,
                expires: Instant::now()
                    + if retry.is_some() {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_secs(30)
                    },
                used: self.clock,
                retry,
            },
        );
        self.prune();
    }
    pub(crate) fn retry_after(&self) -> Option<Duration> {
        if !self.online || self.active.len() >= 2 {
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
        self.cache.retain(|key, entry| {
            entry.expires > now
                || ((entry.picture.is_some() || entry.retry.is_some())
                    && self.visible.contains(key))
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
            self.bytes -= self.cache.remove(&key).unwrap().bytes;
        }
    }
    pub(crate) fn hidden(&mut self) {
        self.visible.clear();
        self.previous.clear();
        self.prune();
    }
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
