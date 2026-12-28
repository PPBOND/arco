use super::*;
use crate::backend::{Backend, Command, Update};
use crate::browser::sessions::discard_oldest;
use crate::test_driver::Driver;
use arco_proto::rpc::{FilePreviewContent, WorkspaceFileResult};
use cpui::accesskit::Role;
use tokio::sync::mpsc::UnboundedReceiver;

/// Request number, status, body and headers.
type Answer = (usize, u16, Vec<u8>, HeaderMap);

#[derive(Clone, Default)]
struct Answers(Arc<Mutex<Vec<Answer>>>);

impl Answers {
    /// Records the answer to request `number`, as WebView2 would take it.
    fn reply(&self, number: usize) -> Reply {
        let log = self.0.clone();
        Reply::new(move |response| {
            log.lock().unwrap().push((
                number,
                response.status().as_u16(),
                response.body().to_vec(),
                response.headers().clone(),
            ));
        })
    }

    fn statuses(&self) -> Vec<(usize, u16)> {
        let mut statuses: Vec<_> = self.0.lock().unwrap().iter().map(|a| (a.0, a.1)).collect();
        statuses.sort();
        statuses
    }

    /// The one answer to request `number`.
    fn get(&self, number: usize) -> (u16, Vec<u8>, HeaderMap) {
        let log = self.0.lock().unwrap();
        let mut found = log.iter().filter(|answer| answer.0 == number);
        let (_, status, body, headers) = found.next().expect("an answer").clone();
        assert!(
            found.next().is_none(),
            "request {number} was answered twice"
        );
        (status, body, headers)
    }
}

fn request(method: &str, token: &str, path: &str) -> Request<()> {
    Request::builder()
        .method(method)
        .uri(format!("arco-preview://{token}.localhost{path}"))
        .body(())
        .unwrap()
}

/// A view whose browser opened `C:\site\index.html`, with its backend's commands recorded.
fn view() -> (Conversation, UnboundedReceiver<Command>, String) {
    let mut app = Conversation::default();
    let (backend, commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    let mut browser = Browser::new(false);
    let token = browser
        .previews
        .open(r"C:\site", "index.html", true)
        .token
        .clone();
    app.browser = Some(Box::new(browser));
    (app, commands, token)
}

/// A request from tab `tab`'s page, as its WebView hands it over.
fn ask(app: &Conversation, tab: u64, request: Request<()>, reply: Reply) {
    let inbox = &app.browser.as_ref().unwrap().previews.inbox;
    inbox.push(Incoming {
        tab,
        request,
        reply,
    });
}

/// The calls of `method` sent since the last look: their RPC ids and parameters.
fn sent(commands: &mut UnboundedReceiver<Command>, method: &str) -> Vec<(u64, Value)> {
    let mut calls = Vec::new();
    while let Ok(command) = commands.try_recv() {
        if let Command::Rpc(id, name, params) = command
            && name == method
        {
            calls.push((id, params));
        }
    }
    calls
}

fn reads(commands: &mut UnboundedReceiver<Command>) -> Vec<(u64, Value)> {
    sent(commands, "workspace.readAsset")
}

#[test]
#[ignore = "requires Windows WebView2"]
fn webview_renders_page_with_relative_styles_and_script() {
    use crate::browser::test_view::{pump, with_configured_view};
    use wry::WebViewBuilderExtWindows;

    let (mut app, mut commands, token) = view();
    let inbox = app.browser.as_ref().unwrap().previews.inbox();
    let (tx, rx) = std::sync::mpsc::channel();
    with_configured_view(
        move |builder| {
            builder
                .with_https_scheme(true)
                .with_asynchronous_custom_protocol(
                    SCHEME.into(),
                    handler(inbox, 1, cpui::Waker::new(|| {})),
                )
                .with_document_title_changed_handler(move |title| {
                    let _ = tx.send(title);
                })
        },
        |webview, _| {
            webview
                .load_url(&page_url(&token, "index.html", None))
                .unwrap();
            pump(|| {
                app.serve_previews();
                for (id, params) in reads(&mut commands) {
                    if params["path"] == "index.html" {
                        let previews = &mut app.browser.as_mut().unwrap().previews;
                        for n in 0..PAGES {
                            previews.open("/other", &format!("{n}.html"), false);
                        }
                        assert_eq!(previews.pages.len(), PAGES);
                    }
                    let (mime, body) = match params["path"].as_str().unwrap() {
                        "index.html" => (
                            "text/html",
                            "<!doctype html><link rel=stylesheet href='css/site.css'><p>Report</p><script src='render.js'></script>",
                        ),
                        "css/site.css" => ("text/css", "p {color: rgb(12, 34, 56)}"),
                        "render.js" => (
                            "text/javascript",
                            "document.title = 'Rendered ' + getComputedStyle(document.querySelector('p')).color",
                        ),
                        _ => ("text/plain", ""),
                    };
                    app.receive_reply(id, chunk(mime, body.as_bytes(), body.len() as u64));
                }
                rx.try_iter()
                    .any(|title| title == "Rendered rgb(12, 34, 56)")
            });
        },
    );
}

fn chunk(mime: &str, data: &[u8], size: u64) -> Value {
    json!({"mimeType": mime, "base64": STANDARD.encode(data), "sizeBytes": size})
}

#[test]
fn addresses_name_a_page_token_and_a_file_inside_its_folder() {
    let token = "0123456789abcdef0123456789abcdef";
    let host = format!("{token}.localhost");
    let file = |path: &str| {
        target(&host, path).map(|(named, file)| {
            assert_eq!(named, token);
            file
        })
    };
    assert_eq!(file("/").as_deref(), Some(""));
    assert_eq!(file("/img/a%20b%23.png").as_deref(), Some("img/a b#.png"));
    assert_eq!(file("/./css//site.css").as_deref(), Some("css/site.css"));
    assert_eq!(file("/docs/").as_deref(), Some("docs/index.html"));
    assert_eq!(
        file("/%E4%B8%AD%E6%96%87.html").as_deref(),
        Some("中文.html")
    );
    for escape in [
        "/..",
        "/a/../b",
        "/a/%2e%2e/b",
        "/a%2F..%2F..%2Fsecret",
        "/..%5Csecret",
        "/a%5Cb.png",
        "/C:/Windows/win.ini",
        "/c%3A/x",
        "/a%00.html",
        "/%zz",
        "/%E4",
        "index.html",
    ] {
        assert_eq!(file(escape), None, "{escape}");
    }
    for host in [
        "0123456789ABCDEF0123456789ABCDEF.localhost",
        "0123456789abcdef.localhost",
        "0123456789abcdef0123456789abcdeg.localhost",
        "0123456789abcdef0123456789abcdef.example.com",
        "0123456789abcdef0123456789abcdef.localhost.example",
        token,
    ] {
        assert!(target(host, "/").is_none(), "{host}");
    }
}

#[test]
fn each_page_gets_a_random_origin_and_its_address_shows_the_file() {
    let mut previews = Previews::default();
    let site = r"C:\site";
    let first = previews.open(site, "index.html", true).token.clone();
    assert_eq!(first.len(), 32);
    assert!(
        first
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(
        previews.open(site, "index.html", true).token,
        first,
        "a page keeps its origin"
    );
    assert_ne!(previews.open(site, "b.html", true).token, first);
    let url = page_url(&first, "a b#?%.html", Some("part-2"));
    assert!(url.starts_with(&format!(
        "https://arco-preview.{first}.localhost/a%20b%23%3F%25.html"
    )));
    assert!(url.ends_with("#part-2"), "{url}");
    let shown = |url: &str| previews.shown(url).map(|shown| shown.path);
    assert_eq!(shown(&url).as_deref(), Some(r"C:\site\a b#?%.html"));
    let origin = format!("https://arco-preview.{first}.localhost");
    assert_eq!(
        shown(&format!("{origin}/")).as_deref(),
        Some(r"C:\site\index.html")
    );
    assert_eq!(
        shown(&format!("{origin}/img/x.png?v=2#top")).as_deref(),
        Some(r"C:\site\img\x.png")
    );
    assert_eq!(shown(&page_url(&"0".repeat(32), "index.html", None)), None);
    // Typed addresses never reach a preview, which only its own page's links open.
    assert!(super::super::address(&url).is_none());
    assert!(super::super::address(&format!("arco-preview.{first}.localhost/")).is_none());
    assert!(super::super::allowed(&url));
    let mut tab = Tab::default();
    tab.show_url(&url, &previews);
    assert!(tab.page.is_some());
    let web = "https://example.org/arco-preview.html";
    tab.show_url(web, &previews);
    assert_eq!(tab.address, web);
    assert!(tab.page.is_none());
    // Only the most recently used pages are kept.
    for n in 0..PAGES {
        previews.open("/srv", &format!("{n}.html"), false);
    }
    assert_eq!(previews.pages.len(), PAGES);
    assert_eq!(previews.shown(&url), None);
}

#[test]
fn links_resolve_against_windows_and_posix_folders() {
    let path = |cwd: &str, link: &str| HostFile::resolve(cwd, link).map(|file| file.path);
    for (cwd, link, expected) in [
        (
            "C:/fixture/workspace",
            "docs/report.html",
            r"C:\fixture\workspace\docs\report.html",
        ),
        (r"D:\proj", r"..\site\.\index.htm", r"D:\site\index.htm"),
        (r"D:\proj", "/abs/x.html", r"D:\abs\x.html"),
        (r"D:\proj", r"E:\other\x.html", r"E:\other\x.html"),
        (r"D:\proj\", r"..\..\..\x.html", r"D:\x.html"),
        (
            r"\\server\share\proj",
            "a.html",
            r"\\server\share\proj\a.html",
        ),
        (
            "/home/me/proj",
            "./out/../report.html",
            "/home/me/proj/report.html",
        ),
        (
            "/home/me/proj",
            "/srv/www/index.html",
            "/srv/www/index.html",
        ),
        ("/home/me/proj", "../../../../a.html", "/a.html"),
        // A POSIX name may hold a backslash, and a file inside a page's folder a tilde.
        ("/home/me", r"dir\name.html", r"/home/me/dir\name.html"),
        ("/srv/site", "~draft/a.html", "/srv/site/~draft/a.html"),
        ("", "D:/a.html", r"D:\a.html"),
    ] {
        assert_eq!(path(cwd, link).as_deref(), Some(expected), "{cwd} {link}");
    }
    for (cwd, link) in [
        ("", "a.html"),
        ("/home/me", " "),
        ("/", ".."),
        (r"\\server", "a.html"),
    ] {
        assert_eq!(HostFile::resolve(cwd, link), None, "{cwd} {link}");
    }
    let file = HostFile::resolve("/home/me", "site/index.html").unwrap();
    assert_eq!(
        (file.folder.as_str(), file.name.as_str()),
        ("/home/me/site", "index.html")
    );
    let root = HostFile::resolve("C:/", "a.html").unwrap();
    assert_eq!(
        (root.folder.as_str(), root.path.as_str()),
        (r"C:\", r"C:\a.html")
    );
    assert!(is_page("a/B.HTML") && is_page(r"c:\x\y.htm"));
    assert!(!is_page("a.html.txt") && !is_page("dir/.html") && !is_page("notes.md"));
}

#[test]
fn html_links_open_rendered_and_other_files_as_source() {
    let mut app = crate::render_tests::conversation_fixture();
    let (backend, mut commands) = Backend::recording();
    app.backend = Some(backend);
    app.product.connected = true;
    app.open_link("docs/Report.HTML#results");
    assert!(app.browser_open());
    let browser = app
        .browser
        .as_ref()
        .expect("an HTML link opens the browser");
    assert_eq!(browser.tabs.len(), 1);
    let tab = &browser.tabs[0];
    let page = tab.page.clone().unwrap();
    assert_eq!(page.path, r"C:\fixture\workspace\docs\Report.HTML");
    assert!(!page.local, "the fixture has no core of its own");
    assert_eq!(tab.address, page.path);
    let url = tab.pending.clone().unwrap();
    assert!(
        url.starts_with("https://arco-preview.") && url.ends_with(".localhost/Report.HTML#results"),
        "{url}"
    );
    assert_eq!(browser.previews.shown(&url), Some(page));
    assert!(sent(&mut commands, "workspace.readFile").is_empty());
    // The tab already showing the file reads it again. Windows ignores the case of the link.
    app.browser.as_mut().unwrap().tabs[0].pending = None;
    app.open_link("./docs/report.html");
    let browser = app.browser.as_ref().unwrap();
    assert_eq!(browser.tabs.len(), 1);
    assert!(
        browser.tabs[0]
            .pending
            .as_deref()
            .unwrap()
            .ends_with("/report.html")
    );
    // Every other file, and a page asked at a line, opens as source in the files panel.
    for (link, path) in [
        ("src/main.rs", "src/main.rs"),
        ("docs/Report.HTML:12", "docs/Report.HTML"),
        ("~/notes.html", "~/notes.html"),
    ] {
        app.open_link(link);
        assert!(app.workspace.open && !app.browser_open(), "{link}");
        assert_eq!(app.workspace.path, path);
        let reads = sent(&mut commands, "workspace.readFile");
        assert_eq!(reads.last().unwrap().1["path"], path);
    }
    assert_eq!(app.browser.as_ref().unwrap().tabs.len(), 1);
}

#[test]
fn lru_waits_for_preview_inbox_queue_and_final_chunk() {
    let mut browser = Browser::new(false);
    browser.select_session("one", 1);
    browser.open_page(
        HostFile::resolve("/site", "index.html").unwrap(),
        false,
        None,
    );
    browser.used();
    let tab = &mut browser.tabs[0];
    let id = tab.id;
    let url = tab.pending.take().unwrap();
    let token = &tab.page.as_ref().unwrap().origin.token;
    let answers = Answers::default();
    browser.previews.inbox.push(Incoming {
        tab: id,
        request: request("GET", token, "/style.css"),
        reply: answers.reply(1),
    });
    let discard = |b: &mut Browser| discard_oldest(std::iter::once(b), |_| Some(url.clone()));
    assert!(!discard(&mut browser), "inbox");
    assert!(!browser.previews.has_pending(id + 1));
    assert!(browser.previews.admit());
    assert!(!discard(&mut browser), "waiting");
    assert!(browser.previews.next_read(7).is_some());
    assert!(!discard(&mut browser), "reading");
    let part = |data: &[u8]| {
        Ok(Asset {
            mime_type: "text/css".into(),
            data: data.to_vec(),
            size_bytes: 3,
        })
    };
    assert!(browser.previews.receive(7, part(b"p")).is_some());
    assert!(!discard(&mut browser), "between chunks");
    assert!(answers.statuses().is_empty());
    assert!(browser.previews.receive(7, part(b"{}")).is_none());
    assert_eq!(answers.get(1).1, b"p{}");
    assert!(discard(&mut browser));
    assert!(browser.previews.live.is_empty());
    assert_ne!(browser.tabs[0].id, id);
}

#[test]
fn cold_preview_restores_its_host_root_fragment_and_relative_assets_after_eviction() {
    for local in [false, true] {
        let mut app = Conversation::default();
        let b = app.reveal_browser();
        b.open_page(
            HostFile::resolve("/site", "start.html").unwrap(),
            local,
            None,
        );
        b.used();
        let tab = &mut b.tabs[0];
        let start = Url::parse(&tab.pending.take().unwrap()).unwrap();
        let tail = "docs/a%20b.html?theme=dark#part%202";
        let old = start.join(tail).unwrap();
        if local {
            // A hidden toolbar can still show the website visited before going back.
            tab.show_url("https://example.test/", &b.previews);
        } else {
            tab.show_url(old.as_str(), &b.previews);
        }
        assert!(discard_oldest(std::iter::once(&mut *b), |_| Some(
            old.to_string()
        )));
        for n in 0..PAGES {
            b.previews.open("/other", &format!("{n}.html"), local);
        }
        assert!(b.previews.shown(old.as_str()).is_none());
        let other = b.previews.open("/site", "start.html", !local);
        assert!(app.reserve_webview());
        let b = app.browser.as_mut().unwrap();
        let (url, focus) = b.tabs[0].take_pending().unwrap();
        assert!(!focus);
        assert!(url.ends_with(tail));
        let shown = b.previews.shown(&url).unwrap();
        assert_eq!(shown.path, "/site/docs/a b.html");
        assert_eq!(shown.local, local);
        assert_ne!(shown.origin.token, other.token);
        assert_eq!(b.previews.pages.len(), PAGES);
        let resource = Url::parse(&url).unwrap().join("../css/site.css").unwrap();
        let answers = Answers::default();
        for (n, path) in ["/", resource.path()].into_iter().enumerate() {
            b.previews.inbox.push(Incoming {
                tab: b.tabs[0].id,
                request: request("GET", &shown.origin.token, path),
                reply: answers.reply(n),
            });
        }
        assert!(b.previews.admit());
        for (id, path) in [(1, "start.html"), (2, "css/site.css")] {
            assert_eq!(
                b.previews.next_read(id).unwrap(),
                json!({
                    "root": "/site", "path": path, "offset": 0
                })
            );
        }
    }
}

#[test]
fn a_file_read_in_chunks_is_answered_once_whole() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    ask(&app, 1, request("GET", &token, "/"), answers.reply(0));
    ask(
        &app,
        1,
        request("GET", &token, "/css/site.css"),
        answers.reply(1),
    );
    app.serve_previews();
    let first = reads(&mut commands);
    assert_eq!(
        first.iter().map(|read| &read.1).collect::<Vec<_>>(),
        [
            &json!({"root": r"C:\site", "path": "index.html", "offset": 0}),
            &json!({"root": r"C:\site", "path": "css/site.css", "offset": 0}),
        ]
    );
    // The core returns 16 bytes at a time here. Each read starts where the last one ended.
    let page = b"<!doctype html><title>Site</title><p>Hello, preview</p>";
    let (mut offset, mut call) = (0, first[0].0);
    loop {
        let end = (offset + 16).min(page.len());
        app.receive_reply(
            call,
            chunk("text/html", &page[offset..end], page.len() as u64),
        );
        offset = end;
        if offset == page.len() {
            break;
        }
        assert!(
            answers.statuses().is_empty(),
            "answered before its last chunk"
        );
        let next = reads(&mut commands);
        assert_eq!(next.len(), 1);
        assert_eq!(next[0].1["offset"], offset);
        call = next[0].0;
    }
    let (status, body, headers) = answers.get(0);
    assert_eq!((status, body.as_slice()), (200, &page[..]));
    assert_eq!(headers[header::CONTENT_TYPE], "text/html");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    assert_eq!(headers["cross-origin-resource-policy"], "same-origin");
    // An empty chunk before the end stops the read with what arrived.
    app.receive_reply(first[1].0, chunk("text/css", b"body{}", 100));
    let next = reads(&mut commands);
    assert_eq!(next[0].1["offset"], 6);
    app.receive_reply(next[0].0, chunk("text/css", b"", 100));
    assert_eq!(answers.get(1).1, b"body{}");
    assert!(reads(&mut commands).is_empty());
    assert!(app.product.pending.is_empty());
}

#[test]
fn binary_asset_reaches_the_waiting_preview() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    ask(
        &app,
        1,
        request("GET", &token, "/raw.png"),
        answers.reply(1),
    );
    app.serve_previews();
    let id = reads(&mut commands)[0].0;
    let data = vec![0, 255, 1, 128];
    app.update_model(crate::backend::Update::Asset(
        id,
        arco_mobile::packet::Asset {
            data: data.clone(),
            mime_type: "image/png".into(),
            size_bytes: 4,
        },
    ));
    assert_eq!(answers.statuses(), [(1, 200)]);
    assert_eq!(answers.get(1).1, data);
    assert!(app.product.pending.is_empty());
}

#[test]
fn failed_reads_answer_as_http_statuses() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    for (n, path) in [
        "/private.html",
        "/missing.png",
        "/lost.js",
        "/odd.css",
        "/huge.bin",
    ]
    .into_iter()
    .enumerate()
    {
        ask(&app, 1, request("GET", &token, path), answers.reply(n));
    }
    ask(&app, 1, request("POST", &token, "/"), answers.reply(5));
    ask(
        &app,
        1,
        request("GET", &"f".repeat(32), "/"),
        answers.reply(6),
    );
    ask(
        &app,
        1,
        request("GET", &token, "/a%2F..%2F..%2Fwin.ini"),
        answers.reply(7),
    );
    app.serve_previews();
    // What cannot be read is answered at once.
    assert_eq!(answers.statuses(), [(5, 405), (6, 404), (7, 404)]);
    assert_eq!(answers.get(5).2[header::ALLOW], "GET, HEAD");
    let calls = reads(&mut commands);
    assert_eq!(calls.len(), 5);
    let refusal = "This file stays private to the host";
    app.reject_reply(calls[0].0, "unauthorized".into(), refusal.into());
    app.reject_reply(calls[1].0, "not_found".into(), "File not found".into());
    app.reject_reply(
        calls[2].0,
        "delivery_unknown".into(),
        "Connection lost".into(),
    );
    app.receive_reply(calls[3].0, json!({"unexpected": true}));
    app.receive_reply(calls[4].0, chunk("application/zip", b"x", MAX_FILE + 1));
    assert_eq!(
        answers.statuses(),
        [
            (0, 403),
            (1, 404),
            (2, 503),
            (3, 503),
            (4, 503),
            (5, 405),
            (6, 404),
            (7, 404)
        ]
    );
    assert_eq!(answers.get(0).1, refusal.as_bytes());
    assert!(app.status.is_empty(), "a page's failures stay in the page");
    assert!(app.product.pending.is_empty());
}

#[test]
fn a_range_is_answered_with_one_read() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    for (n, range) in ["bytes=4-", "bytes=2-5", "bytes=900-"]
        .into_iter()
        .enumerate()
    {
        let mut ranged = request("GET", &token, "/clip.mp4");
        let value = HeaderValue::from_static(range);
        ranged.headers_mut().insert(header::RANGE, value);
        ask(&app, 1, ranged, answers.reply(n));
    }
    ask(
        &app,
        1,
        request("HEAD", &token, "/clip.mp4"),
        answers.reply(3),
    );
    app.serve_previews();
    let calls = reads(&mut commands);
    let offsets: Vec<_> = calls.iter().map(|call| call.1["offset"].clone()).collect();
    assert_eq!(offsets, [json!(4), json!(2), json!(900), json!(0)]);
    let data = b"0123456789";
    app.receive_reply(calls[0].0, chunk("video/mp4", &data[4..], 10));
    app.receive_reply(calls[1].0, chunk("video/mp4", &data[2..], 10));
    app.receive_reply(calls[2].0, chunk("video/mp4", b"", 10));
    // A HEAD answers for a file of any size.
    app.receive_reply(calls[3].0, chunk("video/mp4", data, MAX_FILE + 1));
    let (status, body, headers) = answers.get(0);
    assert_eq!((status, body.as_slice()), (206, &data[4..]));
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 4-9/10");
    assert_eq!(headers[header::ACCEPT_RANGES], "bytes");
    let (status, body, headers) = answers.get(1);
    assert_eq!((status, body.as_slice()), (206, &data[2..6]));
    assert_eq!(headers[header::CONTENT_RANGE], "bytes 2-5/10");
    let (status, _, headers) = answers.get(2);
    assert_eq!(status, 416);
    assert_eq!(headers[header::CONTENT_RANGE], "bytes */10");
    let (status, body, headers) = answers.get(3);
    assert_eq!((status, body.len()), (200, 0));
    assert_eq!(headers[header::CONTENT_TYPE], "video/mp4");
    assert!(reads(&mut commands).is_empty(), "one read each");
}

#[test]
fn the_ninth_read_waits_for_a_free_slot() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    for n in 0..=READS {
        let path = format!("/img/{n}.png");
        ask(&app, 1, request("GET", &token, &path), answers.reply(n));
    }
    app.serve_previews();
    let calls = reads(&mut commands);
    assert_eq!(calls.len(), READS);
    assert!(calls.iter().all(|call| call.1["path"] != "img/8.png"));
    // An update with nothing new sends nothing.
    app.serve_previews();
    assert!(reads(&mut commands).is_empty());
    app.receive_reply(calls[3].0, chunk("image/png", b"png", 3));
    assert_eq!(answers.statuses(), [(3, 200)]);
    let next = reads(&mut commands);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].1["path"], "img/8.png");
}

#[test]
fn a_reopened_browser_ignores_the_previous_pages_reply() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    ask(&app, 1, request("GET", &token, "/"), answers.reply(0));
    app.serve_previews();
    let old = reads(&mut commands)[0].0;
    app.close_browser();

    let mut browser = Browser::new(false);
    let token = browser
        .previews
        .open(r"C:\other", "index.html", true)
        .token
        .clone();
    app.browser = Some(Box::new(browser));
    ask(&app, 1, request("GET", &token, "/"), answers.reply(1));
    app.serve_previews();
    let new = reads(&mut commands)[0].0;
    app.receive_reply(old, chunk("text/html", b"old", 3));
    assert_eq!(answers.statuses(), [(0, 503)]);
    app.receive_reply(new, chunk("text/html", b"new", 3));
    assert_eq!(answers.get(1).1, b"new");
    assert!(app.product.pending.is_empty());
}

#[test]
fn preview_inbox_limits_requests_before_the_next_update() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    for n in 0..=WAITING {
        ask(&app, 1, request("GET", &token, "/"), answers.reply(n));
    }
    assert_eq!(answers.statuses(), [(WAITING, 503)]);
    app.browser.as_mut().unwrap().previews.close_tab(1);
    ask(
        &app,
        2,
        request("GET", &token, "/kept.js"),
        answers.reply(WAITING + 1),
    );
    app.serve_previews();
    let calls = reads(&mut commands);
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1["path"], "kept.js");
    assert_eq!(answers.statuses().len(), WAITING + 1);
}

#[test]
fn every_request_is_answered_once_when_its_tab_or_browser_goes_away() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    let browser = app.browser.as_mut().unwrap();
    browser.add(None);
    browser.add(None);
    let (closing, kept) = (browser.tabs[0].id, browser.tabs[1].id);
    for n in 0..10 {
        let path = format!("/{n}.css");
        ask(
            &app,
            closing,
            request("GET", &token, &path),
            answers.reply(n),
        );
    }
    ask(
        &app,
        kept,
        request("GET", &token, "/kept.js"),
        answers.reply(10),
    );
    app.serve_previews();
    let calls = reads(&mut commands);
    assert_eq!(calls.len(), READS);
    // Closing a tab answers its waiting requests at once, and its reads with their chunk.
    let browser = app.browser.as_mut().unwrap();
    browser.active = 0;
    browser.remove_active();
    assert_eq!(answers.statuses(), [(8, 503), (9, 503)]);
    app.receive_reply(calls[0].0, chunk("text/css", b"a{}", 100));
    assert_eq!(answers.statuses(), [(0, 503), (8, 503), (9, 503)]);
    app.receive_reply(calls[1].0, chunk("text/css", b"b{}", 3));
    assert_eq!(answers.get(1).0, 503);
    let next = reads(&mut commands);
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].1["path"], "kept.js");
    // A request the app has not taken yet, too.
    ask(
        &app,
        kept,
        request("GET", &token, "/late.js"),
        answers.reply(11),
    );
    app.close_browser();
    let answered = answers.statuses();
    assert_eq!(answered, (0..12).map(|n| (n, 503)).collect::<Vec<_>>());
    // A late reply finds nothing to answer.
    app.receive_reply(next[0].0, chunk("text/javascript", b"1", 1));
    for n in 0..12 {
        answers.get(n);
    }
}

#[test]
fn a_lost_connection_answers_the_reads_in_flight() {
    let (mut app, mut commands, token) = view();
    let answers = Answers::default();
    for n in 0..3 {
        let path = format!("/{n}.js");
        ask(&app, 1, request("GET", &token, &path), answers.reply(n));
    }
    app.serve_previews();
    assert_eq!(reads(&mut commands).len(), 3);
    app.update_model(Update::Stopped("Core stopped".into()));
    assert_eq!(answers.statuses(), [(0, 503), (1, 503), (2, 503)]);
    assert!(app.product.pending.is_empty());
}

#[test]
fn a_hidden_computer_reads_its_pages_and_closing_it_answers_them() {
    struct Window(Conversation);
    impl cpui::App for Window {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.poll_computers(ui);
        }
    }
    let home = tempfile::tempdir().unwrap();
    let data_dir = home.path().to_string_lossy().into_owned();
    let mut local = Conversation::default();
    local.product.host.app_info = Some(arco_proto::rpc::AppInfo {
        relay_actions_v1: true,
        version: "1.1.5".into(),
        protocol_version: 1,
        platform: "windows".into(),
        hostname: "local".into(),
        home_dir: data_dir.clone(),
        data_dir,
        remote_client: false,
        full_access: true,
        content_connections: false,
    });
    let mut d = Driver::with_size(Window(local), 400., 300.);
    let (computer, mut commands, token) = view();
    let answers = Answers::default();
    for n in 0..10 {
        let path = format!("/{n}.png");
        ask(
            &computer,
            1,
            request("GET", &token, &path),
            answers.reply(n),
        );
    }
    let card = "4b7d2e6a-61a4-4c8e-9f1d-2a5c7e0b3d91";
    let computer = Conversation::sample_computer(card, "Studio", home.path(), computer);
    d.app.0.relay.sample_computer(computer);
    d.app.0.return_local();
    d.app.0.update_computers(cpui::Waker::new(|| {}));
    assert_eq!(
        reads(&mut commands).len(),
        READS,
        "a hidden computer's pages read through its own circuit"
    );
    assert!(answers.statuses().is_empty());
    d.app.0.relay.sample_disconnect(card);
    let answered = answers.statuses();
    assert_eq!(answered, (0..10).map(|n| (n, 503)).collect::<Vec<_>>());
}

#[test]
fn preview_tabs_show_the_host_file_and_its_actions() {
    struct Fixture(Conversation);
    impl cpui::App for Fixture {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui);
        }
    }
    let path = r"C:\fixture\workspace\docs\report.html";
    for (local, name) in [(true, "browser-preview"), (false, "browser-preview-remote")] {
        let mut app = crate::render_tests::conversation_fixture();
        let (backend, mut commands) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        let mut browser = Browser::new(true);
        browser.open_page(HostFile::resolve("", path).unwrap(), local, None);
        browser.tabs[0].pending = None;
        app.browser = Some(Box::new(browser));
        let mut d = Driver::with_size(Fixture(app), 1280., 800.);
        d.frame();
        crate::render_tests::save(&d.r, name);
        assert_eq!(d.node(Role::TextInput, "网址").value(), Some(path));
        // The tab is named after its file, as the page has no title.
        d.node(Role::Button, "report.html");
        let external = d.nodes().iter().any(|(_, node)| {
            node.role() == Role::Button && node.label() == Some(assets::t("open.browser"))
        });
        assert_eq!(
            external, local,
            "only this PC's file opens in the system browser"
        );
        d.click(Role::Button, "查看源码");
        d.frame();
        assert!(d.app.0.workspace.open && !d.app.0.browser_open());
        assert_eq!(d.app.0.workspace.path, path);
        let reads = sent(&mut commands, "workspace.readFile");
        assert_eq!(reads.last().unwrap().1["path"], path);
    }
}

#[test]
fn the_files_panel_previews_an_open_html_file() {
    struct Files(Conversation);
    impl cpui::App for Files {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_ui(ui);
        }
    }
    let file = |path: &str| {
        json!(WorkspaceFileResult {
            path: path.into(),
            resolved_path: path.into(),
            size_bytes: 12,
            content: FilePreviewContent::Text {
                text: "<p>hello</p>".into(),
                language: Some("html".into()),
                truncated: false,
            },
            review: None,
        })
    };
    let open = |path: &str| {
        let mut app = Conversation::default();
        app.link_ui.available = Some(true);
        app.product.prefs = json!({"language": "en"});
        app.workspace.open = true;
        app.workspace.tab = "files".into();
        app.workspace.cwd = "/home/me/site".into();
        app.read_file(path.into());
        app.receive_reply(app.product.next, file(path));
        Driver::with_size(Files(app), 900., 600.)
    };
    let preview = |d: &Driver<Files>| {
        d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some("Preview page"))
    };
    assert!(!preview(&open("pages/notes.md")));
    let mut d = open("pages/index.htm");
    d.click(Role::Button, "Preview page");
    let app = &d.app.0;
    assert!(!app.workspace.open);
    let tab = &app.browser.as_ref().unwrap().tabs[0];
    let page = tab.page.as_ref().unwrap();
    assert_eq!(page.path, "/home/me/site/pages/index.htm");
    assert!(
        tab.pending
            .as_deref()
            .unwrap()
            .ends_with(".localhost/index.htm")
    );
}
