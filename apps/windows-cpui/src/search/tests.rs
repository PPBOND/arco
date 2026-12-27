use super::*;
use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

fn hits(app: &Conversation) -> SearchResult {
    let rows = [
        ("nas的设置", None, "<mark>nas</mark>的设置"),
        (
            "配置开发环境",
            Some("answer"),
            "请将编译任务交给 <mark>NAS</mark>，保留本地的配置。",
        ),
        (
            "检查 GitHub 构建",
            Some("third"),
            "远端 <mark>nas</mark> 节点可以连接。",
        ),
        (
            "Storage backups",
            Some("fourth"),
            "Back up to <mark>nas</mark> every night.",
        ),
        (
            "调试连接",
            Some("fifth"),
            "连接 <mark>nas</mark> 后同步文件。",
        ),
        (
            "项目构建计划",
            Some("sixth"),
            "局域网中的 <mark>NAS</mark> 正在工作。",
        ),
        ("日志", Some("seventh"), "检查 <mark>NAS</mark> 上的日志。"),
    ];
    SearchResult {
        hits: rows
            .into_iter()
            .enumerate()
            .map(|(index, (title, id, snippet))| {
                let mut thread = app.product.thread.clone().unwrap();
                if index != 1 {
                    thread.id = format!("test-{index}");
                }
                thread.title = title.into();
                thread.updated_at = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_millis() as i64
                    - (index as i64 + 1) * 3_600_000;
                thread.cwd = Some(format!(
                    "C:/projects/{}",
                    ["方案预研", "arco", "flexdb_frostkv", "docs"][index % 4]
                ));
                thread.agent_id = ["codex", "claude", "antigravity"][index % 3].into();
                SearchHit {
                    thread,
                    item_id: id.map(String::from),
                    snippet: snippet.into(),
                }
            })
            .collect(),
    }
}

#[test]
fn snippets_decode_escaped_text_once_and_mark_only_real_hits() {
    let app = crate::render_tests::conversation_fixture();
    let mut hit = hits(&app).hits.remove(1);
    hit.snippet = "&lt;mark&gt;<mark>中文</mark> &amp;lt; <mark>NAS</mark>".into();
    let row = ResultRow::new(hit);
    assert_eq!(row.text, "<mark>中文 &lt; NAS");
    assert_eq!(
        row.marks
            .iter()
            .map(|r| &row.text[r.clone()])
            .collect::<Vec<_>>(),
        ["中文", "NAS"]
    );
}

#[test]
fn opening_a_body_hit_reveals_the_known_message_and_clears_old_results() {
    let mut app = crate::render_tests::conversation_fixture();
    app.snapshot_ready = true;
    app.submit_find();
    let previous = app.product.next;
    app.product.search.receive(hits(&app));
    app.open_search_result(1);
    app.receive_reply(previous, json!({"matches":[{"ordinal":0}]}));
    assert_eq!(app.find_reveal, Some(3));
    app.reset_search();
    assert!(app.product.search.results.is_empty());
}

#[test]
fn search_pages_preserve_selection_and_reject_late_title_replies() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.search.query = "nas".into();
    app.request_search(true, 6);
    let preview = app.product.next;
    app.request_search(false, 6);
    let full = app.product.next;
    let mut first = hits(&app);
    first.hits.truncate(6);
    app.receive_reply(full, serde_json::to_value(first).unwrap());
    assert!(app.product.search.more);
    app.receive_reply(preview, json!({"hits":[]}));
    assert_eq!(app.product.search.results.len(), 6);
    app.product.search.navigated = true;
    app.product.search.active = 2;
    app.request_search(false, 12);
    let mut next = hits(&app);
    next.hits.swap(2, 3);
    app.receive_reply(app.product.next, serde_json::to_value(next).unwrap());
    assert_eq!(app.product.search.active, 3);
    assert!(!app.product.search.more);
}

#[test]
fn a_failed_search_expansion_keeps_the_results_without_requesting_more() {
    let mut app = crate::render_tests::conversation_fixture();
    app.product.search.query = "nas".into();
    app.request_search(false, 7);
    let results = serde_json::to_value(hits(&app)).unwrap();
    app.receive_reply(app.product.next, results);
    assert!(app.product.search.more);
    app.request_search(false, 14);
    app.reject_reply(app.product.next, "busy".into(), "Busy".into());
    let search = &app.product.search;
    assert_eq!(search.results.len(), 7);
    assert!(!search.waiting && !search.more);
}

#[test]
fn outdated_results_and_cancelled_jumps_are_ignored() {
    let mut app = crate::render_tests::conversation_fixture();
    let result = hits(&app);
    app.fetch("search.threads", json!({"query":"old"}), "search");
    let old = app.product.next;
    app.reset_search();
    app.receive_reply(old, serde_json::to_value(result).unwrap());
    assert!(app.product.search.results.is_empty());
    app.search_jump = Some(("remote".into(), "nas".into()));
    app.has_more = true;
    app.resolve_search_jump();
    let pending = app.product.next;
    app.cancel_find_reveal();
    app.receive_reply(
        pending,
        json!({"matches":[{"ordinal":5,"itemId":"remote","count":1}]}),
    );
    assert_eq!(app.find_reveal, None);
}

struct Page(Conversation, bool);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
        if std::mem::take(&mut self.1) {
            ui.open_dialog("search");
        }
        self.0.search_dialog(ui);
    }
}
#[test]
fn global_search_layout_and_keyboard() {
    for (width, height, dark, name) in [
        (900., 610., false, "search-light"),
        (900., 610., true, "search-dark"),
        (375., 500., false, "search-narrow"),
    ] {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.search.query = "nas".into();
        let fonts = assets::fonts(&app.product.prefs);
        let mut frame = Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap();
        let mut ctx = Context::new(Theme {
            motion: 0.,
            ..if dark { Theme::dark() } else { Theme::light() }
        });
        let mut page = Page(app, true);
        ctx.frame(&mut frame, &mut page);
        page.0.product.search.due = None;
        page.0.product.search.receive(hits(&page.0));
        for _ in 0..4 {
            ctx.frame(&mut frame, &mut page);
        }
        crate::render_tests::save(&frame, name);
        let tree = ctx.accessibility();
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Button && n.label() == Some("nas的设置"))
        );
        ctx.input.keys.push(Key::Down);
        ctx.frame(&mut frame, &mut page);
        assert_eq!(page.0.product.search.active, 1);
    }
}
