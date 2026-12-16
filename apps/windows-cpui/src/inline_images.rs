use crate::document::Picture;
use arco_proto::rpc::FilePreviewContent;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) type Key = (String, String);
pub(crate) enum Preview {
    Link,
    Placeholder,
    Picture(Rc<RefCell<Picture>>),
}
const BUDGET: usize = 12 * 1024 * 1024;
struct Entry {
    picture: Option<Rc<RefCell<Picture>>>,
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
    online: bool,
    clock: u64,
    bytes: usize,
}
impl Images {
    pub(crate) fn begin(&mut self, online: bool) {
        self.wanted.clear();
        self.seen.clear();
        std::mem::swap(&mut self.previous, &mut self.visible);
        self.visible.clear();
        self.online = online;
    }
    pub(crate) fn preview(&mut self, cwd: &str, href: &str) -> Preview {
        let Some(path) = local_path(cwd, href) else {
            return Preview::Link;
        };
        self.get_local(cwd, path)
            .map_or(Preview::Placeholder, Preview::Picture)
    }

    #[cfg(test)]
    pub(crate) fn get(&mut self, cwd: &str, path: &str) -> Option<Rc<RefCell<Picture>>> {
        match self.preview(cwd, path) {
            Preview::Picture(picture) => Some(picture),
            _ => None,
        }
    }

    fn get_local(&mut self, cwd: &str, path: String) -> Option<Rc<RefCell<Picture>>> {
        let key = (cwd.into(), path);
        self.visible.insert(key.clone());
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
            && self.wanted.len() < 64
            && self.seen.insert(key.clone())
        {
            self.wanted.push((key, attempt));
        }
        None
    }
    pub(crate) fn requests(&mut self) -> Vec<Key> {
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
                bytes,
                expires: Instant::now() + Duration::from_secs(30),
                used: self.clock,
                retry: None,
            },
        );
        self.prune();
    }
    pub(crate) fn failed(&mut self, key: Key, transient: bool) {
        let Some(attempt) = self.active.remove(&key) else {
            return;
        };
        let retry = (transient && attempt == 0).then_some(1);
        self.cache.insert(
            key,
            Entry {
                picture: None,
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
            (entry.picture.is_some() && self.visible.contains(key))
                || entry.retry.is_some()
                || entry.expires > now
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
        if self.cache.len() <= 64 && self.bytes <= BUDGET {
            return;
        }
        let mut oldest: Vec<_> = self
            .cache
            .iter()
            .map(|(key, entry)| (self.visible.contains(key), entry.used, key.clone()))
            .collect();
        oldest.sort_by_key(|(visible, used, _)| (*visible, *used));
        for (visible, _, key) in oldest {
            if self.cache.len() <= 64 && (self.bytes <= BUDGET || visible) {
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
    if root.starts_with("//")
        || !(root.starts_with('/')
            || root.as_bytes().get(1) == Some(&b':') && root.as_bytes().get(2) == Some(&b'/'))
    {
        return None;
    }
    let raw = href.split(['#', '?']).next()?.trim();
    let raw = if raw.to_ascii_lowercase().starts_with("file:") {
        let url = reqwest::Url::parse(raw).ok()?;
        if url.host_str().is_some_and(|host| !host.is_empty()) {
            return None;
        }
        url.to_file_path().ok()?.to_string_lossy().into_owned()
    } else {
        decode(raw)?
    };
    let raw = raw.replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    if raw.starts_with("//") || raw.contains('\0') {
        return None;
    }
    let windows = root.as_bytes().get(1) == Some(&b':');
    let prefix = format!("{root}/");
    let inside = if windows {
        raw.get(..prefix.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(&prefix))
    } else {
        raw.starts_with(&prefix)
    };
    let raw = if inside { &raw[prefix.len()..] } else { raw };
    if raw.starts_with('/') || raw.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            ".." => return None,
            "" | "." => {}
            other => parts.push(other),
        }
    }
    let path = parts.join("/");
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp").then_some(path)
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
