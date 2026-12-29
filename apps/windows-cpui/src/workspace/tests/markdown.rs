use super::*;
use crate::application::WorkspaceRequest;

/// Alternating real preview frames, with file I/O and fixture creation outside the timer.
#[cfg(windows)]
#[test]
#[ignore = "offscreen preview and scroll cost"]
fn perf_file_return() {
    use std::time::{Duration, Instant};
    struct Preview(Conversation);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.open = true;
    app.workspace.cwd = "C:/work".into();
    app.workspace.tab = "files".into();
    app.workspace.status = json!({"root":"C:/work","isRepo":true});
    let mut d = crate::test_driver::Driver::with_size(Preview(app), 960., 640.);
    let review = std::env::var_os("ARCO_PREVIEW_REVIEW").is_some();
    let doc = if review {
        (0..200).map(|i| format!(
            "## {i} 数据读取与写入\n\n> 状态说明。通过 `read_{i}` 和 `write_{i}` 接口读取数据，支持多个客户端同时访问。\n\n\
             |编号|原始设计|修改方案|章节|\n|---|---|---|---|\n\
             |{i}|按块读取并等待所有并发请求完成|**改为批量读取**，通过 `cache_{i}` 查询已有记录。|2.3|\n\
             |{i}|每次写入一条记录|合并写入相邻的记录，保证不同对象的生命周期相互独立。|4.1|\n\n\
             1. **验证结果**。依次读取每个数据块，并检查返回的版本和长度是否符合预期。\n\n"
        )).collect()
    } else {
        "# Sample report\n\nBody **text** and `code`.\n\n- First\n- Second\n\n".repeat(800)
    };
    let code: String = (0..3000)
        .map(|i| format!("let item_{i} = compute({i});\n"))
        .collect();
    let step = std::env::var("ARCO_PREVIEW_STEP")
        .ok()
        .and_then(|s| s.parse::<f32>().ok())
        .unwrap_or(360.);
    for n in 0..6 {
        for (path, language, body) in [("a.md", "markdown", &doc), ("b.rs", "rust", &code)] {
            let mut reply = file(
                path,
                FilePreviewContent::Text {
                    text: body.clone(),
                    language: Some(language.into()),
                    truncated: false,
                },
            );
            reply["sizeBytes"] = json!(body.len());
            if review && path == "a.md" {
                reply["review"] =
                    json!({"snapshot":"report","lastLine":body.lines().count(),"notes":[]});
            }
            let leaving_settled = d.app.0.workspace.code.source.settled();
            let started = Instant::now();
            d.app.0.read_file(path.into());
            d.app.0.receive_reply(d.app.0.product.next, reply);
            let handler = started.elapsed();
            let pending = d.app.0.workspace.code_pending;
            let before = &d.app.0.workspace.code.source;
            let (count, time) = (before.on_demand, before.on_demand_time);
            let mut frames = 0;
            loop {
                d.frame();
                frames += 1;
                let w = &d.app.0.workspace;
                if !w.lines.is_empty() && (path != "a.md" || !w.markdown.is_empty()) {
                    break;
                }
                assert!(started.elapsed() < Duration::from_secs(10));
                std::thread::sleep(Duration::from_millis(1));
            }
            let first = started.elapsed();
            let t = d.ctx.frame_times();
            let first_us = [t.build, t.layout, t.prepare, t.draw].map(|v| v.as_micros() as u64);
            let source = &d.app.0.workspace.code.source;
            let highlighted = source.on_demand - count;
            let highlight_us = (source.on_demand_time - time).as_micros() as u64;
            assert_eq!(d.app.0.workspace.lines.len(), body.lines().count());
            d.ctx.input.pointer = Some((480., 320.));
            let mut scroll = Vec::with_capacity(40);
            let mut phases = Vec::with_capacity(40);
            let mut passes = Vec::with_capacity(40);
            // The file opens at the top. Scroll into the document before returning.
            for delta in [step, -step] {
                for _ in 0..20 {
                    d.ctx.input.scroll = delta;
                    let start = Instant::now();
                    let output = d.frame();
                    scroll.push(start.elapsed().as_secs_f64() * 1000.);
                    let times = d.ctx.frame_times();
                    passes.push(times.passes);
                    phases.push([
                        times.build.as_micros() as u64,
                        times.layout.as_micros() as u64,
                        times.prepare.as_micros() as u64,
                        times.draw.as_micros() as u64,
                        output.damaged as u64,
                    ]);
                }
            }
            if review && n == 1 && path == "a.md" {
                crate::render_tests::save(&d.r, "markdown-review-return");
            }
            if n > 0 {
                println!(
                    "PERF {}",
                    json!({"test":path,"handler_ms":handler.as_secs_f64()*1000.,
                    "first_ms":first.as_secs_f64()*1000.,"frames":frames,"scroll_ms":scroll,
                    "leaving_settled":leaving_settled,"pending":pending,"first_us":first_us,
                    "highlighted":highlighted,"highlight_us":highlight_us,
                    "step":step,"passes":passes,"phases_us_and_damage":phases})
                );
            }
        }
    }
}

#[cfg(windows)]
#[test]
fn readme_html_renders_and_refreshes_in_place() {
    struct Preview(Conversation);
    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.open = true;
    app.workspace.cwd = "C:/work".into();
    app.workspace.tab = "files".into();
    app.workspace.source = true;
    app.read_file("README.md".into());
    assert!(!app.workspace.source);
    let doc = |title: &str| {
        file(
            "README.md",
            FilePreviewContent::Text {
                text: format!(
                    "<h1 align=\"center\">{title}</h1>\n\n<p>Review <strong>changes</strong> &amp; <a href=\"docs/help.md\">help</a></p>\n\n<script>alert(1)</script>\n\n## Markdown\n\n`<b>literal</b>`\n\n<picture>\n<img src=\"docs/ui.png\" alt=\"UI\">\n</picture>"
                ),
                language: Some("markdown".into()),
                truncated: false,
            },
        )
    };
    app.receive_reply(app.product.next, doc("First"));
    assert_eq!(app.workspace.markdown_ranges[0], (1, 1));
    assert!(app.workspace.markdown.iter().any(|b| matches!(b.content(),crate::document::Block::InlineImage {path,..} if path=="docs/ui.png")));
    let mut d = crate::test_driver::Driver::with_size(Preview(app), 640., 520.);
    let shown = |d: &crate::test_driver::Driver<Preview>| {
        d.nodes()
            .into_iter()
            .filter_map(|(_, n)| n.value().or(n.label()).map(str::to_owned))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let first = shown(&d);
    assert!(
        first.contains("First") && first.contains("changes") && first.contains("<b>literal</b>"),
        "{first}"
    );
    assert!(!first.contains("alert(1)") && !first.contains("<h1") && !first.contains("&amp;"));
    d.node(cpui::accesskit::Role::Link, "help");
    d.app.0.refresh_open_workspace();
    let request = d.app.0.product.next;
    d.app.0.receive_reply(request, doc("Updated"));
    d.frame();
    let after = shown(&d);
    assert!(
        after.contains("Updated") && !after.contains("First"),
        "{after}"
    );
    crate::render_tests::save(&d.r, "readme-refreshed");
    d.app.0.refresh_open_workspace();
    let request = d.app.0.product.next;
    d.app.0.receive_reply(
        request,
        file(
            "README.md",
            FilePreviewContent::Text {
                text: include_str!("../../../../../README.md").to_owned(),
                language: Some("markdown".into()),
                truncated: false,
            },
        ),
    );
    d.app.0.finish_preview();
    for _ in 0..6 {
        d.frame();
    }
    let readme = shown(&d);
    assert!(
        !readme.contains("<p align")
            && !readme.contains("<img src")
            && !readme.contains("<table")
            && !readme.contains("download.svg"),
        "{readme}"
    );
    crate::render_tests::save(&d.r, "readme-project");
}

#[cfg(windows)]
#[test]
fn markdown_drag_opens_one_comment_and_stages_it_in_the_original_draft() {
    use cpui::accesskit::Role;
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
            self.0.review_composer(ui);
        }
    }
    let mut app = Conversation::default();
    app.selected = "codex:original".into();
    app.drafts
        .insert(app.selected.clone(), "Existing draft".into());
    app.workspace.cwd = "C:/repo".into();
    app.read_file("docs/design.md".into());
    let body = format!(
        "# 设计文档\n\n第一段需要复核。\n\n第二段涉及并发写入。\n\n{}",
        "较长的正文，继续说明边界情况。\n\n".repeat(3200)
    );
    let last = body.lines().count();
    let mut preview = file(
        "docs/design.md",
        FilePreviewContent::Text {
            text: body,
            language: Some("markdown".into()),
            truncated: false,
        },
    );
    preview["review"] = json!({"snapshot":"version-1","lastLine":last,"notes":[]});
    app.receive_reply(app.product.next, preview);
    app.finish_preview();
    let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 560.);
    for _ in 0..3 {
        d.frame();
    }
    let point = |text: &str, offset: f32| {
        let rect = d
            .nodes()
            .into_iter()
            .find(|(_, n)| n.value() == Some(text))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        (rect.x0 as f32 + offset, ((rect.y0 + rect.y1) * 0.5) as f32)
    };
    let start = point("第一段需要复核。", 2.);
    let end = point("第二段涉及并发写入。", 94.);
    d.ctx.input.pointer = Some(start);
    d.frame();
    d.frame();
    assert_eq!(d.app.0.workspace.markdown_hover, Some(1));
    crate::render_tests::save(&d.r, "markdown-hover");
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.frame();
    d.ctx.input.pointer = Some(end);
    d.frame();
    assert!(d.app.0.workspace.selection.is_none());
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    for _ in 0..4 {
        d.frame();
    }
    assert_eq!(d.app.0.workspace.selection, Some(("source".into(), 3, 5)));
    d.click(Role::MultilineTextInput, assets::t("review.add"));
    d.ctx.input.text.push_str("请核对并发写入");
    d.frame();
    assert_eq!(d.app.0.workspace.note, "请核对并发写入");
    d.frame();
    crate::render_tests::save(&d.r, "markdown-comment");
    d.click(Role::Button, assets::t("common.save"));
    let request = d.app.0.product.next;
    let (params, id) = d.app.0.workspace.note_attempt.clone().unwrap();
    assert_eq!(params["snapshot"], "version-1");
    assert_eq!(params["startLine"], 3);
    assert_eq!(params["endLine"], 5);
    d.app.0.receive_reply(request, json!({"id":id,"path":"docs/design.md","snapshot":"version-1","side":"source","startLine":3,"endLine":5,"text":"请核对并发写入"}));
    for _ in 0..3 {
        d.frame();
    }
    assert!(d.app.0.workspace.selection.is_none());
    assert_eq!(d.app.0.product.composer.reviews["codex:original"].len(), 1);
    assert_eq!(d.app.0.drafts["codex:original"], "Existing draft");
}

#[test]
fn markdown_links_start_from_the_file_folder_and_anchors_find_their_heading_row() {
    assert_eq!(
        markdown_target("C:/work", "C:/work/docs", "guide.md"),
        "docs/guide.md"
    );
    assert_eq!(
        markdown_target("C:/work", "c:/work/docs", "../a/b.md"),
        "a/b.md"
    );
    assert_eq!(
        markdown_target("C:/work", "C:/work/docs", "./../../up.md"),
        "C:/up.md"
    );
    assert_eq!(markdown_target("/repo", "/repo", "x/./y.md"), "x/y.md");
    assert_eq!(
        markdown_target("C:/work", "C:/work/docs", "D:/a.md"),
        "D:/a.md"
    );
    let mut workspace = Workspace {
        cwd: "C:\\work".into(),
        path: "docs/readme.md".into(),
        ..Default::default()
    };
    assert_eq!(workspace.markdown_base(), "C:/work/docs");
    workspace.path = "readme.md".into();
    assert_eq!(workspace.markdown_base(), "C:/work");
    let text = "# Intro\n\nBody\n\n```\n# not a heading\n```\n\nSet Up Guide\n---\n\n## Intro\n";
    let (_, ranges) = crate::document::markdown_with_ranges(text);
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    workspace.markdown_ranges = ranges.clone();
    workspace.markdown_headings = markdown_headings(&lines, &ranges);
    let anchors: Vec<&str> = workspace
        .markdown_headings
        .iter()
        .map(|(anchor, _)| anchor.as_str())
        .collect();
    assert_eq!(anchors, ["intro", "set-up-guide", "intro-1"]);
    for (anchor, line) in [("intro", 1), ("Set-Up-Guide", 9), ("intro-1", 12)] {
        let row = workspace.heading_row(anchor).unwrap();
        let (start, end) = ranges[row];
        assert!(start <= line && line <= end, "{anchor}: {:?}", ranges[row]);
    }
    assert_eq!(workspace.heading_row("missing"), None);
}

#[cfg(windows)]
#[test]
fn markdown_workspace_images_zoom_without_a_selected_chat_and_links_keep_the_workspace() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
            self.0.image_dialog(ui);
        }
    }
    for zoom in [false, true] {
        let mut app = Conversation::default();
        app.product.cwd = "C:/different".into();
        app.workspace.cwd = "C:/work".into();
        app.read_file("doc.md".into());
        app.receive_reply(
            app.product.next,
            file(
                "doc.md",
                FilePreviewContent::Text {
                    text: "![art](pic.png) [document](notes%20two.md)".into(),
                    language: Some("markdown".into()),
                    truncated: false,
                },
            ),
        );
        app.inline_images.begin(true, false, 1.);
        app.inline_images.get("C:/work", "pic.png");
        let key = app.inline_images.requests().pop().unwrap();
        app.inline_images.finish(
            key,
            Some(FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: String::new(),
                full_size: None,
            }),
        );
        let picture = app.inline_images.get("C:/work", "pic.png").unwrap();
        *picture.borrow_mut() =
            Picture::Still(cpui::Bitmap::from_rgba(64, 64, vec![255; 64 * 64 * 4]).unwrap());
        let mut d = crate::test_driver::Driver::with_size(Page(app), 700., 600.);
        assert!(d.app.0.selected.is_empty());
        if zoom {
            d.click(
                cpui::accesskit::Role::Button,
                crate::assets::t("native.previewImage"),
            );
            assert!(
                d.nodes()
                    .iter()
                    .any(|(_, node)| node.label() == Some("100%"))
            );
        } else {
            d.click(cpui::accesskit::Role::Link, "document");
            assert_eq!(d.app.0.workspace.cwd, "C:/work");
            assert_eq!(d.app.0.workspace.path, "notes two.md");
        }
    }
}

#[cfg(windows)]
#[test]
fn inserting_context_during_a_text_selection_cannot_copy_a_different_row() {
    let mut app = Conversation::default();
    app.read_diff("file.rs".into(), None, None);
    app.receive_reply(
        app.product.next,
        json!({"path":"file.rs","snapshot":"file","binary":false,"truncated":false,"notes":[],
            "gaps":[{"beforeRow":0,"oldLine":1,"newLine":1,"count":1}],
            "rows":[{"kind":"context","oldLine":2,"newLine":2,"text":"intended selection"}]}),
    );
    verify_selection_after_expansion(app)
}

#[cfg(windows)]
fn verify_selection_after_expansion(app: Conversation) {
    let mut d = crate::test_driver::Driver::with_size(SelectionPage(app), 700., 400.);
    d.click(
        cpui::accesskit::Role::Button,
        crate::assets::t("native.expandContext"),
    );
    let context = d.app.0.product.next;
    let bounds = d
        .nodes()
        .iter()
        .find(|(_, node)| {
            node.label() == Some("intended selection") || node.value() == Some("intended selection")
        })
        .unwrap()
        .1
        .bounds()
        .unwrap();
    d.ctx.input.pointer = Some((bounds.x0 as f32 + 1., (bounds.y0 + bounds.y1) as f32 / 2.));
    d.ctx.input.pressed = true;
    d.ctx.input.down = true;
    d.frame();
    d.ctx.input.pointer = Some((bounds.x1 as f32 - 1., (bounds.y0 + bounds.y1) as f32 / 2.));
    d.frame();
    d.ctx.input.released = true;
    d.ctx.input.down = false;
    d.frame();
    d.ctx.input.keys.push(cpui::Key::Copy);
    let copy = d.frame().clipboard.or(d.frame().clipboard);
    assert!(
        copy.as_deref()
            .is_some_and(|text| text.contains("intended")),
        "fixture must establish a real selection: {copy:?}"
    );
    d.app.0.receive_reply(
        context,
        json!([{"kind":"context","oldLine":1,"newLine":1,"text":"inserted must not be copied"}]),
    );
    assert!(d.app.0.workspace.error.is_empty());
    d.frame();
    d.ctx.input.keys.push(cpui::Key::Copy);
    let copy = d.frame().clipboard.or(d.frame().clipboard);
    assert!(
        copy.as_deref()
            .is_none_or(|text| !text.contains("inserted")),
        "stale selection copied another row: {copy:?}"
    );
}

#[cfg(windows)]
struct SelectionPage(Conversation);
#[cfg(windows)]
impl cpui::App for SelectionPage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.diff_ui(ui);
    }
}

#[cfg(windows)]
#[test]
fn unwrapped_patch_reuses_width_until_scale_context_or_snapshot_changes() {
    let mut app = Conversation::default();
    app.product.prefs["codeWrap"] = json!(false);
    app.read_diff("a.rs".into(), None, None);
    let mut base = json!({
        "path":"a.rs", "snapshot":"s", "binary":false, "truncated":false, "notes":[],
        "gaps":[{"beforeRow":0,"oldLine":1,"newLine":1,"count":1}],
        "rows":[{"kind":"context","text":"base","oldLine":2,"newLine":2}]
    });
    app.receive_reply(app.product.next, base.clone());
    let mut d = crate::test_driver::Driver::new(SelectionPage(app));
    let width = d.app.0.workspace.code.width;
    assert!(width > 0.);
    let reopen = |app: &mut Conversation| {
        app.read_file("other".into());
        app.read_diff("a.rs".into(), None, None);
    };
    reopen(&mut d.app.0);
    d.frame();
    assert_eq!(d.app.0.workspace.code.width, width);
    assert_eq!(d.app.0.workspace.code.measured_bytes, 0);
    reopen(&mut d.app.0);
    d.app.0.product.prefs["fontMono"] = json!("fixture mono");
    d.frame();
    assert_eq!(d.app.0.workspace.code.measured_bytes, "base".len());
    reopen(&mut d.app.0);
    d.ctx.set_system_text_scale(1.5);
    d.frame();
    d.frame();
    let scaled = d.app.0.workspace.code.width;
    assert!(scaled > width);
    assert_eq!(d.app.0.workspace.code.measured_bytes, "base".len());

    d.app
        .0
        .workspace
        .insert_context(
            1,
            1,
            1,
            json!([
                {"kind":"context","text":"a much wider line","oldLine":1,"newLine":1}
            ]),
        )
        .unwrap();
    d.frame();
    assert!(d.app.0.workspace.code.width > scaled);
    reopen(&mut d.app.0);
    d.frame();
    assert_eq!(d.app.0.workspace.code.width, scaled);
    base["snapshot"] = json!("changed");
    base["rows"][0]["text"] = json!("x");
    d.app.0.receive_reply(d.app.0.product.next, base);
    d.frame();
    assert!(d.app.0.workspace.code.width < scaled);
    assert_eq!(d.app.0.workspace.code.measured_bytes, 1);
}

#[cfg(windows)]
#[test]
fn source_and_diff_wrap_short_rows_and_scroll_unwrapped_text_horizontally() {
    for diff in [false, true] {
        for text_scale in [1., 1.5] {
            let mut positions = Vec::new();
            for wrap in [true, false] {
                let mut app = Conversation::default();
                let long = format!("中文 = value; {}", "abcdefghij".repeat(20));
                app.product.prefs["codeWrap"] = json!(wrap);
                if diff {
                    app.read_diff("file.rs".into(), None, None);
                    app.receive_reply(
                        app.product.next,
                        json!({"snapshot":"file","gaps":[],"notes":[],"rows":[
                            {"kind":"added","oldLine":null,"newLine":1,"text":long},
                            {"kind":"context","oldLine":1,"newLine":2,"text":"second marker"}
                        ]}),
                    );
                } else {
                    app.read_file("file.rs".into());
                    app.receive_reply(
                        app.product.next,
                        file(
                            "file.rs",
                            FilePreviewContent::Text {
                                text: format!("{long}\nsecond marker"),
                                language: Some("rust".into()),
                                truncated: false,
                            },
                        ),
                    );
                }
                let d = crate::test_driver::Driver::with_size(WrappingPage(app, diff), 400., 600.);
                verify_wrapped_rows(d, text_scale, &mut positions, wrap, long);
            }
            assert!(
                positions[0] > positions[1] + 40.,
                "wrapping must keep the next row below its text: {positions:?}"
            );
        }
    }
}

#[cfg(windows)]
fn verify_wrapped_rows(
    mut d: crate::test_driver::Driver<WrappingPage>,
    text_scale: f32,
    positions: &mut Vec<f64>,
    wrap: bool,
    long: String,
) {
    d.ctx.set_system_text_scale(text_scale);
    d.frame();
    d.frame();
    let find = |d: &crate::test_driver::Driver<WrappingPage>, text: &str| {
        d.nodes()
            .into_iter()
            .find(|(_, n)| n.value() == Some(text) || n.label() == Some(text))
            .unwrap()
            .1
            .bounds()
            .unwrap()
    };
    let marker = find(&d, "second marker");
    positions.push(marker.y0);
    if wrap {
        let bounds = find(&d, &long);
        assert!(
            bounds.x1 <= 400.5,
            "wrapped line extends outside the preview: {bounds:?}"
        );
    } else {
        assert!(
            marker.y0 <= f64::from(20. * text_scale + 4.),
            "unwrapped row must occupy one line: {marker:?}"
        );
        let before = marker.x0;
        d.ctx.input.pointer = Some((300., 100.));
        d.ctx.input.scroll_x = 200.;
        d.frame();
        d.frame();
        assert!(
            find(&d, "second marker").x0 < before - 100.,
            "horizontal scroll must move source text"
        );
    }
}

#[cfg(windows)]
struct WrappingPage(Conversation, bool);
#[cfg(windows)]
impl cpui::App for WrappingPage {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if self.1 {
            self.0.diff_ui(ui);
        } else {
            self.0.source_ui(ui);
        }
    }
}

#[cfg(windows)]
#[test]
fn source_scrolling_fetches_and_displays_blame_beyond_line_two_thousand() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.source_ui(ui);
        }
    }
    let mut app = Conversation::default();
    app.workspace.detail = Detail::File { blame: true };
    app.workspace.lines = (0..30000).map(|i| format!("source {i}")).collect();
    app.workspace.file["review"] = json!({"snapshot":"file"});
    let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
    let response = json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":30000,
            "ranges":[{"startLine":1,"lineCount":30000,"commit":"full-commit-id","sourceLine":1}],"commits":[]});
    let first = d.app.0.product.next;
    d.app.0.receive_reply(first, response.clone());
    d.frame();
    d.ctx.input.pointer = Some((450., 300.));
    d.ctx.input.scroll = 50000.;
    d.frame();
    d.frame();
    let page = d.app.0.product.next;
    assert!(page > first, "scrolled viewport must request another page");
    d.app.0.receive_reply(page, response);
    d.frame();
    assert!(d.app.0.workspace.blame.line(2500).is_some());
    assert!(
        d.nodes().iter().any(
            |(_, n)| n.role() == cpui::accesskit::Role::Button && n.label() == Some("full-com")
        )
    );
    assert!(d.nodes().len() < 300, "source view must stay virtual");
}

#[cfg(windows)]
#[test]
fn blame_uses_full_commit_ids_and_uncommitted_lines_are_not_commit_buttons() {
    struct Page(Conversation);
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.workspace_ui(ui);
        }
    }
    for commit in [Some("0123456789abcdef0123456789abcdef01234567"), None] {
        let mut app = Conversation::default();
        app.workspace.path = "file.rs".into();
        app.workspace.detail = Detail::File { blame: true };
        app.workspace.file = text("file.rs");
        app.workspace.lines = vec!["source".into()];
        app.workspace.blame.request(0, 1, 1);
        app.workspace.blame.receive(serde_json::from_value(json!({"path":"file.rs","snapshot":"head","fileSnapshot":"file","lineCount":1,"ranges":[{"startLine":1,"lineCount":1,"commit":commit,"sourceLine":1}],"commits":[]})).unwrap(),Some("file"));
        let mut d = crate::test_driver::Driver::with_size(Page(app), 900., 600.);
        if let Some(id) = commit {
            d.click(cpui::accesskit::Role::Button, "01234567");
            assert_eq!(d.app.0.workspace.detail, Detail::Commit(id.into()));
            let request = d.app.0.product.next;
            d.app.0.receive_reply(
                request,
                json!({"id":id,"message":"commit","files":[{"path":"changed.rs"}]}),
            );
            d.frame();
            d.click(cpui::accesskit::Role::Button, "changed.rs");
            assert_eq!(d.app.0.workspace.detail, Detail::CommitDiff(id.into()));
            d.app.0.back_detail();
            assert_eq!(d.app.0.workspace.detail, Detail::Commit(id.into()));
            d.app.0.back_detail();
            assert_eq!(d.app.0.workspace.detail, Detail::File { blame: true });
            let mut preview = text("file.rs");
            preview["review"] = json!({"snapshot":"file","lastLine":2,"notes":[]});
            d.app.0.receive_reply(d.app.0.product.next, preview);
            assert!(matches!(
                d.app.0.product.pending.get(&d.app.0.product.next),
                Some(Pending::Workspace(WorkspaceRequest::Blame { .. }))
            ));
        } else {
            assert!(
                !d.nodes()
                    .iter()
                    .any(|(_, n)| n.role() == cpui::accesskit::Role::Button
                        && n.label() == Some("未提交"))
            );
            assert!(d.app.0.product.pending.is_empty());
        }
    }
}
