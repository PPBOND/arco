//! Renders HTML files from a conversation's host as a browser would, with the styles, scripts,
//! images and fonts beside them. Each opened page gets an origin of its own,
//! `https://arco-preview.<token>.localhost`, served from the folder that holds it. Its WebView
//! hands every request to the UI thread, which reads the file through this view's own backend
//! with `workspace.readAsset`, so a paired computer's page reads from that computer over the
//! relay. Nothing typed into the address bar reaches these origins.
use super::{Browser, Conversation, Tab, Ui, Url, assets};
use crate::application::Pending;
use arco_mobile::packet::Asset;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{HashMap, VecDeque},
    rc::Rc,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};
use wry::{
    RequestAsyncResponder,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header},
};

/// The custom protocol, which WebView2 serves as `https://arco-preview.<host>`.
pub(super) const SCHEME: &str = "arco-preview";
/// The first label of every preview host.
const HOST: &str = "arco-preview.";
const PREFIX: &str = "https://arco-preview.";
/// Opened pages whose tokens are kept. The least recently used is forgotten first.
const PAGES: usize = 64;
/// Asset reads in flight per view. Later requests wait their turn.
const READS: usize = 8;
/// Requests waiting for a read. A page asking more at once gets 503 for the rest.
const WAITING: usize = 512;
/// The largest file served whole, held until its last chunk arrives. With `READS` this bounds a
/// view's buffered bytes to 256 MiB. Media asks for ranges, each answered with one read.
const MAX_FILE: u64 = 32 << 20;

type Body = Cow<'static, [u8]>;

/// Whether a link names an HTML page, which opens rendered rather than as source.
pub(super) fn is_page(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && (extension.eq_ignore_ascii_case("html") || extension.eq_ignore_ascii_case("htm"))
    })
}

/// Whether text names a preview origin, such as a WebView2 default title.
pub(super) fn names_preview(text: &str) -> bool {
    text.contains(HOST)
}

/// Only the origin matters for a canonical URL. A normal page can mention a preview in its path.
pub(super) fn preview_address(url: &str) -> bool {
    url.starts_with(PREFIX)
}

/// A file on a conversation's host, which may run Windows or a POSIX system.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct HostFile {
    /// The full path, as the host writes it.
    path: String,
    /// The folder holding the file, which a preview of it serves.
    folder: String,
    name: String,
}

impl HostFile {
    /// Resolves `link`, a path as a conversation writes it, against the thread's folder `cwd` on
    /// its host: `C:/repo` and `docs/../a.html` give `C:\repo\a.html`, `/home/me` and `./a.html`
    /// give `/home/me/a.html`. `.` and `..` resolve here, as the core reads no path with `..`.
    /// None for a relative link without a folder.
    fn resolve(cwd: &str, link: &str) -> Option<Self> {
        let drive = |path: &str| {
            let bytes = path.as_bytes();
            bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
        };
        let (cwd, link) = (cwd.trim(), link.trim());
        if link.is_empty() {
            return None;
        }
        let full = if drive(link) || link.starts_with("\\\\") {
            link.to_owned()
        } else if link.starts_with(['/', '\\']) && drive(cwd) {
            // A rooted path on a Windows host stays on the folder's drive.
            format!("{}{link}", &cwd[..2])
        } else if link.starts_with(['/', '\\']) {
            link.to_owned()
        } else if cwd.is_empty() {
            return None;
        } else {
            format!("{cwd}/{link}")
        };
        let windows = drive(&full) || full.starts_with("\\\\");
        let (prefix, rest) = if let Some(unc) = full.strip_prefix("\\\\") {
            let mut parts = unc.splitn(3, ['\\', '/']);
            let (server, share) = (parts.next()?, parts.next()?);
            if server.is_empty() || share.is_empty() {
                return None;
            }
            (format!("\\\\{server}\\{share}"), parts.next().unwrap_or(""))
        } else if windows {
            (full[..2].to_owned(), &full[2..])
        } else {
            (String::new(), full.as_str())
        };
        let mut parts = Vec::new();
        for part in rest.split(|c: char| c == '/' || (windows && c == '\\')) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                part => parts.push(part),
            }
        }
        let name = parts.pop()?.to_owned();
        let separator = if windows { "\\" } else { "/" };
        // The root keeps its separator: `C:\`, `\\server\share\` or `/`.
        let folder = format!("{prefix}{separator}{}", parts.join(separator));
        let path = if parts.is_empty() {
            format!("{folder}{name}")
        } else {
            format!("{folder}{separator}{name}")
        };
        Some(Self { path, folder, name })
    }
}

/// The host file a preview tab shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Shown {
    pub(super) path: String,
    /// The file is on this PC, so the system browser can open it too.
    pub(super) local: bool,
    // A link into a subfolder still resolves resources against the original root.
    origin: Rc<Origin>,
}

impl Shown {
    pub(super) fn name(&self) -> &str {
        self.path.rsplit(['/', '\\']).next().unwrap_or(&self.path)
    }
}

/// Windows hosts ignore case in paths. The same link resolves to the same spelling otherwise.
fn same_path(a: &str, b: &str) -> bool {
    let windows = a.as_bytes().get(1) == Some(&b':') || a.starts_with("\\\\");
    a == b || windows && a.eq_ignore_ascii_case(b)
}

/// 128 random bits as 32 lowercase hex digits. A v4 UUID fixes its version and variant bits in
/// bytes 6 and 8, so only its 14 other bytes are taken.
fn token() -> String {
    use std::fmt::Write;
    let mut bytes = Vec::with_capacity(28);
    for _ in 0..2 {
        let uuid = uuid::Uuid::new_v4().into_bytes();
        bytes.extend_from_slice(&uuid[..6]);
        bytes.push(uuid[7]);
        bytes.extend_from_slice(&uuid[9..]);
    }
    bytes[..16]
        .iter()
        .fold(String::with_capacity(32), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// The address of `name` in the page `token` serves, with a `#fragment` to scroll to.
fn page_url(token: &str, name: &str, fragment: Option<&str>) -> String {
    let mut url = Url::parse(&format!("https://{HOST}{token}.localhost/")).expect("preview origin");
    url.path_segments_mut()
        .expect("an https address has a path")
        .pop_if_empty()
        .push(name);
    url.set_fragment(fragment.filter(|fragment| !fragment.is_empty()));
    url.into()
}

/// The page token and file a preview request names: `<token>.localhost` and `/img/a%20b.png`
/// give the token and `img/a b.png`. `/` gives an empty path for the page itself and `/docs/` the
/// folder's `index.html`. None for any other host, `..`, a backslash, a colon or a bad escape.
fn target<'a>(host: &'a str, path: &str) -> Option<(&'a str, String)> {
    let (token, rest) = host.split_once('.')?;
    if !rest.eq_ignore_ascii_case("localhost")
        || token.len() != 32
        || !token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return None;
    }
    let path = crate::inline_images::decode(path.strip_prefix('/')?)?;
    if path.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            part => parts.push(part),
        }
    }
    let mut file = parts.join("/");
    if path.ends_with('/') && !file.is_empty() {
        file.push_str("/index.html");
    }
    Some((token, file))
}

/// The first and last byte a `Range: bytes=first-[last]` header asks for. Several ranges or a
/// suffix are served whole instead.
fn range(headers: &HeaderMap) -> Option<(u64, Option<u64>)> {
    let value = headers.get(header::RANGE)?.to_str().ok()?;
    let (first, last) = value.trim().strip_prefix("bytes=")?.split_once('-')?;
    let first = first.trim().parse().ok()?;
    let last = match last.trim() {
        "" => None,
        last => Some(last.parse().ok().filter(|last| *last >= first)?),
    };
    Some((first, last))
}

/// The answer to one page request. Each request gets exactly one: a reply dropped unanswered,
/// when its tab, browser or view goes away, answers 503, as the page would wait forever.
pub(super) struct Reply(Option<Box<dyn FnOnce(Response<Body>) + Send>>);

impl Reply {
    pub(super) fn new(send: impl FnOnce(Response<Body>) + Send + 'static) -> Self {
        Self(Some(Box::new(send)))
    }

    fn send(&mut self, response: Response<Body>) {
        if let Some(send) = self.0.take() {
            send(response);
        }
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        if let Some(send) = self.0.take() {
            send(text(StatusCode::SERVICE_UNAVAILABLE, "Unavailable"));
        }
    }
}

/// What every answer carries. The token stays with the page: no link sends it on, and no other
/// origin embeds the files.
fn private(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("same-origin"),
    );
}

fn text(status: StatusCode, message: &str) -> Response<Body> {
    let message = match message.trim() {
        "" => status.canonical_reason().unwrap_or("Unavailable"),
        message => message,
    };
    let mut response = Response::new(Body::Owned(
        message.chars().take(300).collect::<String>().into_bytes(),
    ));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    private(headers);
    response
}

fn file(status: StatusCode, mime: &str, body: Vec<u8>) -> Response<Body> {
    let length = HeaderValue::from(body.len());
    let mut response = Response::new(Body::Owned(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    let mime = HeaderValue::from_str(mime)
        .ok()
        .filter(|mime| !mime.is_empty());
    headers.insert(
        header::CONTENT_TYPE,
        mime.unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    headers.insert(header::CONTENT_LENGTH, length);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    private(headers);
    response
}

/// A failed read as HTTP: a refused file is 403, a lost or busy connection 503, and anything
/// else 404. The core's reason shows in the page if the page itself failed.
fn failure(code: &str, message: &str) -> Response<Body> {
    match code {
        "unauthorized" => text(StatusCode::FORBIDDEN, message),
        "invalid_response" => text(StatusCode::SERVICE_UNAVAILABLE, message),
        "delivery_unknown" | "not_sent" | "busy" => text(StatusCode::SERVICE_UNAVAILABLE, ""),
        _ => text(StatusCode::NOT_FOUND, message),
    }
}

/// A request a tab's page made, waiting for the UI thread.
pub(super) struct Incoming {
    tab: u64,
    request: Request<()>,
    reply: Reply,
}

/// The requests the tabs' pages made since the last update. WebView2 asks on the UI thread, but
/// wry requires a handler that could run anywhere.
#[derive(Default)]
pub(super) struct Inbox {
    ready: AtomicBool,
    requests: Mutex<Vec<Incoming>>,
}

impl Inbox {
    /// Queues a request. True when the inbox was empty, so the app needs waking.
    fn push(&self, incoming: Incoming) -> bool {
        let mut requests = self.requests.lock().unwrap_or_else(PoisonError::into_inner);
        if requests.len() >= WAITING {
            return false;
        }
        requests.push(incoming);
        !self.ready.swap(true, Ordering::AcqRel)
    }

    /// Takes the queued requests, after one atomic load when there are none.
    fn take(&self) -> Vec<Incoming> {
        if !self.ready.load(Ordering::Acquire) {
            return Vec::new();
        }
        self.ready.store(false, Ordering::Release);
        std::mem::take(&mut *self.requests.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A tab's handler for its page's requests. WebView2 calls it inside an event on the UI thread,
/// so it only queues the request and wakes the app, which answers it from its next update.
pub(super) fn handler(
    inbox: Arc<Inbox>,
    tab: u64,
    waker: cpui::Waker,
) -> impl Fn(&str, Request<Vec<u8>>, RequestAsyncResponder) + Send + Sync + 'static {
    move |_: &str, request: Request<Vec<u8>>, responder: RequestAsyncResponder| {
        let reply = Reply::new(move |response| responder.respond(response));
        let incoming = Incoming {
            tab,
            request: request.map(drop),
            reply,
        };
        if inbox.push(incoming) {
            waker.wake();
        }
    }
}

/// `workspace.readAsset`'s result: at most 2 MiB of the file from the offset asked.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Chunk {
    mime_type: String,
    base64: String,
    size_bytes: u64,
}

/// An opened page: the host folder its origin serves and the file it opens with.
#[derive(Debug, PartialEq, Eq)]
struct Origin {
    token: String,
    folder: String,
    name: String,
}

struct Page {
    origin: Rc<Origin>,
    local: bool,
}

/// A request read chunk by chunk.
struct Job {
    tab: u64,
    reply: Reply,
    folder: String,
    path: String,
    head: bool,
    /// The first and last byte a range request asks for.
    range: Option<(u64, Option<u64>)>,
    /// Where the next read starts.
    offset: u64,
    body: Vec<u8>,
    /// Its tab closed: the job ends, answered, when the read in flight returns.
    closed: bool,
}

enum Step {
    More,
    Answer(Response<Body>),
}

impl Job {
    fn read(&self) -> Value {
        json!({"root": self.folder, "path": self.path, "offset": self.offset})
    }

    fn take(&mut self, chunk: Asset) -> Step {
        let size = chunk.size_bytes;
        if let Some((first, last)) = self.range {
            return Step::Answer(partial(chunk, first, last));
        }
        if self.head {
            let mut response = file(StatusCode::OK, &chunk.mime_type, Vec::new());
            response.headers_mut().remove(header::CONTENT_LENGTH);
            return Step::Answer(response);
        }
        if size > MAX_FILE {
            return Step::Answer(text(
                StatusCode::SERVICE_UNAVAILABLE,
                "File too large to preview",
            ));
        }
        let read = chunk.data.len() as u64;
        if self.offset.saturating_add(read) > MAX_FILE {
            return Step::Answer(text(
                StatusCode::SERVICE_UNAVAILABLE,
                "File too large to preview",
            ));
        }
        if self.body.is_empty() {
            self.body = chunk.data;
            self.body
                .reserve_exact((size as usize).saturating_sub(self.body.len()));
        } else {
            self.body.extend_from_slice(&chunk.data);
        }
        self.offset += read;
        if read == 0 || self.offset >= size {
            let body = std::mem::take(&mut self.body);
            return Step::Answer(file(StatusCode::OK, &chunk.mime_type, body));
        }
        Step::More
    }
}

/// A range answer: what one read returned from `first`, up to `last`.
fn partial(chunk: Asset, first: u64, last: Option<u64>) -> Response<Body> {
    let size = chunk.size_bytes;
    let mut data = chunk.data;
    if data.is_empty() || first >= size {
        let mut response = text(StatusCode::RANGE_NOT_SATISFIABLE, "");
        if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
            response.headers_mut().insert(header::CONTENT_RANGE, value);
        }
        return response;
    }
    let end = last
        .unwrap_or(u64::MAX)
        .min(first + data.len() as u64 - 1)
        .min(size - 1);
    data.truncate((end - first + 1) as usize);
    let mut response = file(StatusCode::PARTIAL_CONTENT, &chunk.mime_type, data);
    if let Ok(value) = HeaderValue::from_str(&format!("bytes {first}-{end}/{size}")) {
        response.headers_mut().insert(header::CONTENT_RANGE, value);
    }
    response
}

/// The pages a browser opened and the requests they wait on.
#[derive(Default)]
pub(super) struct Previews {
    inbox: Arc<Inbox>,
    pages: Vec<Page>,
    // A live controller can request a lazy asset long after its last visible frame.
    live: HashMap<u64, Rc<Origin>>,
    waiting: VecDeque<Job>,
    reading: HashMap<u64, Job>,
    /// A loop sends reads, so a read refused inside it does not start another.
    sending: bool,
}

impl Previews {
    pub(super) fn inbox(&self) -> Arc<Inbox> {
        self.inbox.clone()
    }

    /// Only checked under controller pressure, never on a frame or a chunk.
    pub(super) fn has_pending(&self, tab: u64) -> bool {
        self.reading
            .values()
            .any(|job| job.tab == tab && !job.closed)
            || self.waiting.iter().any(|job| job.tab == tab)
            || (self.inbox.ready.load(Ordering::Acquire)
                && self
                    .inbox
                    .requests
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .iter()
                    .any(|request| request.tab == tab))
    }

    fn open(&mut self, folder: &str, name: &str, local: bool) -> Rc<Origin> {
        let known = self.pages.iter().position(|page| {
            page.origin.folder == folder && page.origin.name == name && page.local == local
        });
        if let Some(index) = known {
            let page = self.pages.remove(index);
            let origin = page.origin.clone();
            self.pages.push(page);
            return origin;
        }
        if self.pages.len() >= PAGES {
            let oldest = self.pages.iter().position(|page| {
                !self
                    .live
                    .values()
                    .any(|origin| Rc::ptr_eq(origin, &page.origin))
            });
            self.pages.remove(oldest.unwrap_or(0));
        }
        let origin = Rc::new(Origin {
            token: token(),
            folder: folder.into(),
            name: name.into(),
        });
        self.pages.push(Page {
            origin: origin.clone(),
            local,
        });
        origin
    }

    /// The address can outlive the bounded registry. Change only its origin token.
    pub(super) fn restore(&mut self, tab: &mut Tab) {
        let (Some(shown), Some(url)) = (&mut tab.page, &mut tab.pending) else {
            return;
        };
        let old = &shown.origin;
        if self
            .pages
            .last()
            .is_some_and(|page| Rc::ptr_eq(&page.origin, old))
            || !url
                .strip_prefix(PREFIX)
                .and_then(|rest| rest.strip_prefix(old.token.as_str()))
                .is_some_and(|suffix| suffix.starts_with(".localhost/"))
        {
            return;
        }
        let origin = self.open(&old.folder, &old.name, shown.local);
        if !Rc::ptr_eq(old, &origin) {
            url.replace_range(PREFIX.len()..PREFIX.len() + old.token.len(), &origin.token);
            shown.origin = origin;
        }
    }

    /// The host file a preview address shows.
    pub(super) fn shown(&self, url: &str) -> Option<Shown> {
        if !preview_address(url) {
            return None;
        }
        let url = Url::parse(url).ok()?;
        let host = url.host_str()?.strip_prefix(HOST)?;
        let (token, path) = target(host, url.path())?;
        let page = self.pages.iter().find(|page| page.origin.token == token)?;
        let path = if path.is_empty() {
            &page.origin.name
        } else {
            &path
        };
        Some(Shown {
            path: HostFile::resolve(&page.origin.folder, path)?.path,
            local: page.local,
            origin: page.origin.clone(),
        })
    }

    /// Takes what the pages asked since the last call: answers at once what cannot be read and
    /// queues the rest. True when something was queued.
    fn admit(&mut self) -> bool {
        let mut queued = false;
        for Incoming {
            tab,
            request,
            mut reply,
        } in self.inbox.take()
        {
            let head = match *request.method() {
                Method::GET => false,
                Method::HEAD => true,
                _ => {
                    let mut response = text(StatusCode::METHOD_NOT_ALLOWED, "");
                    let allow = HeaderValue::from_static("GET, HEAD");
                    response.headers_mut().insert(header::ALLOW, allow);
                    reply.send(response);
                    continue;
                }
            };
            let uri = request.uri();
            let Some((folder, path)) = uri
                .host()
                .and_then(|host| target(host, uri.path()))
                .and_then(|(token, path)| self.page(tab, token, path))
            else {
                reply.send(text(StatusCode::NOT_FOUND, ""));
                continue;
            };
            if self.waiting.len() >= WAITING {
                reply.send(text(StatusCode::SERVICE_UNAVAILABLE, ""));
                continue;
            }
            let range = range(request.headers()).filter(|_| !head);
            self.waiting.push_back(Job {
                tab,
                reply,
                folder,
                path,
                head,
                offset: range.map_or(0, |(first, _)| first),
                range,
                body: Vec::new(),
                closed: false,
            });
            queued = true;
        }
        queued
    }

    /// Resolve subsequent assets of the same document without scanning the origin registry.
    fn page(&mut self, tab: u64, token: &str, path: String) -> Option<(String, String)> {
        let origin = match self.live.get(&tab) {
            Some(origin) if origin.token == token => origin,
            _ => {
                let index = self
                    .pages
                    .iter()
                    .position(|page| page.origin.token == token)?;
                let page = self.pages.remove(index);
                self.live.insert(tab, page.origin.clone());
                self.pages.push(page);
                &self.live[&tab]
            }
        };
        let path = if path.is_empty() {
            origin.name.clone()
        } else {
            path
        };
        Some((origin.folder.clone(), path))
    }

    /// The next waiting request to read, while fewer than `READS` reads are in flight.
    fn next_read(&mut self, id: u64) -> Option<Value> {
        if self.reading.len() >= READS {
            return None;
        }
        let job = self.waiting.pop_front()?;
        let read = job.read();
        self.reading.insert(id, job);
        Some(read)
    }

    /// Takes the result of `id`'s read. The next read of the same request, or None once it is
    /// answered and its slot is free.
    fn receive(&mut self, id: u64, result: Result<Asset, (String, String)>) -> Option<Value> {
        let mut job = self.reading.remove(&id)?;
        if job.closed {
            return None;
        }
        let step = match result {
            Ok(value) => job.take(value),
            Err((code, message)) => Step::Answer(failure(&code, &message)),
        };
        match step {
            Step::More => {
                let read = job.read();
                self.reading.insert(id, job);
                Some(read)
            }
            Step::Answer(response) => {
                job.reply.send(response);
                None
            }
        }
    }

    /// A closed tab's waiting requests end now, and its reads with the chunk in flight.
    pub(super) fn close_tab(&mut self, tab: u64) {
        self.live.remove(&tab);
        // Answer outside the lock: the responder calls back into WebView2.
        let closed = self
            .inbox
            .requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extract_if(.., |request| request.tab == tab)
            .collect::<Vec<_>>();
        drop(closed);
        self.waiting.retain(|job| job.tab != tab);
        for job in self.reading.values_mut() {
            if job.tab == tab {
                job.closed = true;
                job.body = Vec::new();
            }
        }
    }
}

impl Browser {
    /// Shows `file` rendered. The tab already on it reads it anew; otherwise a new tab opens.
    pub(super) fn open_page(&mut self, file: HostFile, local: bool, fragment: Option<&str>) {
        let origin = self.previews.open(&file.folder, &file.name, local);
        let url = page_url(&origin.token, &file.name, fragment);
        let open = self.tabs.iter().position(|tab| {
            tab.page
                .as_ref()
                .is_some_and(|page| page.local == local && same_path(&page.path, &file.path))
        });
        match open {
            Some(index) => self.activate(index),
            None => self.add(None),
        }
        let tab = &mut self.tabs[self.active];
        tab.navigate(url);
        tab.address.clone_from(&file.path);
        tab.page = Some(Shown {
            path: file.path,
            local,
            origin,
        });
    }
}

impl Tab {
    /// Shows where the page is: a preview's file on its host, or the web address.
    pub(super) fn show_url(&mut self, url: &str, previews: &Previews) {
        self.picking = None;
        if let Some(shown) = previews.shown(url) {
            self.address.clone_from(&shown.path);
            self.page = Some(shown);
        } else if !preview_address(url) {
            url.clone_into(&mut self.address);
            self.page = None;
        }
    }
}

impl Conversation {
    /// Opens an HTML file of this conversation's host rendered in the browser pane. False leaves
    /// the link to the files panel: another kind of file, one with no folder to resolve it, or a
    /// `~` path that only the host can expand.
    pub(crate) fn open_page(&mut self, cwd: &str, path: &str, fragment: Option<&str>) -> bool {
        if !is_page(path) || path.starts_with('~') || !self.browser_available() {
            return false;
        }
        let Some(file) = HostFile::resolve(cwd, path) else {
            return false;
        };
        // Only a file this process's core serves is on this PC.
        let local = self.core.upgrade().is_some();
        self.reveal_browser().open_page(file, local, fragment);
        true
    }

    /// The files panel's button that shows the HTML file at `path` rendered. None for other files.
    pub(crate) fn page_button(&mut self, ui: &mut Ui<'_>, path: &str) {
        if !is_page(path) || self.link_ui.available == Some(false) {
            return;
        }
        let label = if assets::language(&self.product.prefs).starts_with("zh") {
            "预览网页"
        } else {
            "Preview page"
        };
        if assets::button(ui, "globe", label) {
            if self.open_page("", path, None) {
                ui.request_repaint();
            } else if self.link_ui.available == Some(false) {
                self.show_browser(ui, None);
            }
        }
    }

    /// Shows a preview's file as source in the files panel.
    pub(super) fn view_page_source(&mut self, path: String) {
        self.show_workspace("files");
        self.read_file(path);
    }

    /// Hands what the pages asked since the last update to this view's backend. Costs one atomic
    /// load when no page asked anything, and nothing without a browser. A hidden pane's pages
    /// still load, and a paired computer's view runs this while it is hidden too.
    pub(crate) fn serve_previews(&mut self) {
        if let Some(browser) = self.browser.as_deref_mut()
            && browser.previews.admit()
        {
            self.read_assets();
        }
    }

    /// Sends waiting reads while slots are free. A read refused at once, as while closing,
    /// answers its request inside `rpc`, and this loop takes the next.
    fn read_assets(&mut self) {
        let Some(browser) = self.browser.as_deref_mut() else {
            return;
        };
        if std::mem::replace(&mut browser.previews.sending, true) {
            return;
        }
        while let Some(browser) = self.browser.as_deref_mut() {
            // The first RPC id stays unique even if the browser closes and reopens mid-read.
            let job = self.product.next + 1;
            let Some(read) = browser.previews.next_read(job) else {
                break;
            };
            self.rpc("workspace.readAsset", read, Pending::Asset(job));
        }
        if let Some(browser) = self.browser.as_deref_mut() {
            browser.previews.sending = false;
        }
    }

    /// A read's reply or failure. A closed browser answered its requests when it went away.
    pub(crate) fn asset_json_reply(&mut self, job: u64, value: Value) {
        let Some(read) = self
            .browser
            .as_deref()
            .and_then(|browser| browser.previews.reading.get(&job))
        else {
            return;
        };
        let result = serde_json::from_value::<Chunk>(value)
            .ok()
            .and_then(|chunk| {
                let data = if read.head || read.closed {
                    Vec::new()
                } else if read.range.is_some() {
                    // An undecodable range is unsatisfiable, like an empty range.
                    STANDARD.decode(chunk.base64).unwrap_or_default()
                } else {
                    STANDARD.decode(chunk.base64).ok()?
                };
                Some(Asset {
                    data,
                    mime_type: chunk.mime_type,
                    size_bytes: chunk.size_bytes,
                })
            })
            .ok_or_else(|| ("invalid_response".into(), "Invalid response".into()));
        self.asset_reply(job, result);
    }

    pub(crate) fn asset_reply(&mut self, job: u64, result: Result<Asset, (String, String)>) {
        let Some(browser) = self.browser.as_deref_mut() else {
            return;
        };
        match browser.previews.receive(job, result) {
            Some(read) => self.rpc("workspace.readAsset", read, Pending::Asset(job)),
            None => self.read_assets(),
        }
    }
}

#[cfg(test)]
mod tests;
