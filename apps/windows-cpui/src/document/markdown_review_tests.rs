use super::*;
use crate::typography::{GAP, ITEM_GAP, heading_room, heading_size};

#[test]
fn prepared_blocks_are_send_and_localize_images_without_decoding_or_changing_order() {
    fn is_send<T: Send>() {}
    is_send::<PreparedBlock>();
    let prepared = prepare(ItemKind::user(vec![
        ContentBlock::Text {
            text: "Message after the image".into(),
        },
        ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some("encoded".into()),
            uri: None,
        },
        ContentBlock::File {
            path: "file.txt".into(),
            name: None,
        },
    ]));
    let localized: Vec<_> = prepared.into_iter().map(localize).collect();
    let Block::Image(image) = &localized[0] else {
        panic!("Image must keep the original first slot")
    };
    assert!(
        matches!(&*image.borrow(), Picture::Encoded { mime, data } if mime == "image/png" && data == "encoded")
    );
    assert!(matches!(&localized[1], Block::Note(name) if name == "file.txt"));
    assert!(matches!(&localized[2], Block::User(text) if text == "Message after the image"));
    for text in [
        "# Title\n\n**text** and $x$",
        "| a | b |\n|---|---|\n| 1 | 2 |",
        "```rust\nlet n = 1;\n```",
    ] {
        let prepared = prepare(ItemKind::AgentMessage {
            text: text.into(),
            streaming: false,
        });
        let localized: Vec<_> = prepared.into_iter().map(localize).collect();
        assert_eq!(
            localized.iter().map(signature).collect::<Vec<_>>(),
            markdown(text).iter().map(signature).collect::<Vec<_>>()
        );
    }
}

fn signature(block: &Block) -> String {
    if let Block::Markup { layout, block } = block {
        return format!(
            "markup:{:?}:{:?}:{}",
            layout.path,
            layout.markers,
            signature(block)
        );
    }
    let runs = |runs: &[Run]| {
        runs.iter()
            .map(|run| {
                format!(
                    "{}:{:?}:{}:{}:{}:{}:{}:{:?}:{}",
                    run.text,
                    run.link,
                    run.bold,
                    run.italic,
                    run.code,
                    run.math,
                    run.strike,
                    run.role,
                    run.heading
                )
            })
            .collect::<Vec<_>>()
            .join("|")
    };
    match block {
        Block::Paragraph(text, size) => format!("paragraph:{size}:{}", runs(text)),
        Block::CodeHeader(language, text) => format!("code:{language}:{text}"),
        Block::Highlighted(text) => format!("highlight:{}", runs(text)),
        Block::CodeEnd => "code-end".into(),
        Block::Table(cells, header) => format!(
            "table:{header}:{}",
            cells
                .iter()
                .map(|cell| runs(cell))
                .collect::<Vec<_>>()
                .join("/")
        ),
        Block::InlineImage { path, alt } => format!("image:{path}:{alt}"),
        Block::Formula(text) => format!("math:{text}"),
        Block::Diagram(source) => format!("diagram:{source}"),
        Block::CodeFold(hidden) => format!("code-fold:{hidden}"),
        Block::Rule => "rule".into(),
        _ => panic!("unexpected Markdown block"),
    }
}

#[test]
fn long_settled_code_folds_to_its_first_lines_and_reopens_with_identical_lines_in_lists() {
    for indent in ["", "- "] {
        let code: String = (1..=25)
            .map(|n| {
                format!(
                    "{}  let line_{n} = {n};\n",
                    if indent.is_empty() { "" } else { "  " }
                )
            })
            .collect();
        let source = format!(
            "{indent}```rust\n{code}{}```\n\n---\n\nAfter",
            if indent.is_empty() { "" } else { "  " }
        );
        let mut blocks = markdown(&source);
        let whole: Vec<String> = blocks.iter().map(signature).collect();
        assert_eq!(whole.iter().filter(|s| s.contains("rule")).count(), 1);
        let header = whole.iter().position(|s| s.contains("code:rust")).unwrap();
        fold_code(&mut blocks, |_| false);
        let lazy: Vec<Block> = history_markdown(&source)
            .into_iter()
            .map(localize)
            .collect();
        assert_eq!(
            lazy.iter().map(signature).collect::<Vec<_>>(),
            blocks.iter().map(signature).collect::<Vec<_>>()
        );
        let fold = header + 1 + CODE_SHOWN;
        assert!(matches!(blocks[fold].content(), Block::CodeFold(13)));
        assert!(matches!(blocks[fold + 1].content(), Block::CodeEnd));
        assert_eq!(blocks.len(), whole.len() - 13 + 1);
        // The control keeps the container indentation but no list marker of its own.
        if let Some(layout) = blocks[fold].markup() {
            assert_eq!(layout.path, blocks[fold - 1].markup().unwrap().path);
            assert!(layout.markers.is_empty() && layout.before.is_none());
        } else {
            assert!(indent.is_empty());
        }
        assert_eq!(toggle_code(&mut blocks, fold), Some(header));
        let opened: Vec<String> = blocks.iter().map(signature).collect();
        let end = header + 1 + 25;
        assert_eq!(
            opened[..end],
            whole[..end],
            "Opening restores the very same lines"
        );
        assert!(matches!(blocks[end].content(), Block::CodeFold(0)));
        assert_eq!(opened[end + 1..], whole[end..]);
        assert_eq!(toggle_code(&mut blocks, end), Some(header));
        assert!(matches!(blocks[fold].content(), Block::CodeFold(13)));
        // An opened block keeps its control to fold it again.
        let mut reopened = markdown(&source);
        fold_code(&mut reopened, |ordinal| ordinal == 0);
        assert!(matches!(reopened[end].content(), Block::CodeFold(0)));
    }
    let mut short = markdown(&format!("```\n{}```\n", "line\n".repeat(CODE_FOLD)));
    let before = short.len();
    fold_code(&mut short, |_| false);
    assert_eq!(short.len(), before, "A block of 20 lines stays whole");
}

#[test]
fn crlf_code_keeps_one_row_per_line_in_preview_history_and_chat() {
    for count in [CODE_FOLD, CODE_FOLD + 1] {
        let lf = format!("> ```text\n{}> ```\n", "> 内容\n".repeat(count));
        let crlf = lf.replace('\n', "\r\n");
        let rows = |blocks: &[Block]| blocks.iter().map(signature).collect::<Vec<_>>();
        let expected = rows(&markdown(&lf));
        assert_eq!(expected.len(), count + 2);
        let (preview, ranges) = markdown_with_ranges(&crlf);
        assert_eq!(rows(&preview), expected);
        assert_eq!(ranges, vec![(1, count as u32 + 2); count + 2]);
        assert_eq!(rows(&markdown_stream(&crlf).0), expected);
        let mut chat = markdown(&crlf);
        fold_code(&mut chat, |_| false);
        let history: Vec<_> = history_markdown(&crlf).into_iter().map(localize).collect();
        assert_eq!(rows(&chat), rows(&history));
        if count == CODE_FOLD {
            assert_eq!(rows(&chat), expected);
        } else {
            assert!(matches!(chat[CODE_SHOWN + 1].content(), Block::CodeFold(9)));
        }
    }
}

#[test]
fn many_fences_keep_source_order_and_stable_indices_after_folding() {
    let mut blocks: Vec<Block> = vec![Block::Rule];
    let mut expected = Vec::new();
    for index in 0..512 {
        let lines = if index % 3 == 0 {
            CODE_FOLD
        } else {
            CODE_FOLD + 7
        };
        blocks.push(Block::CodeHeader(String::new(), index.to_string()));
        blocks.extend((0..lines).map(|_| Block::Highlighted(Vec::new())));
        blocks.push(Block::CodeEnd);
        if lines > CODE_FOLD {
            expected.push(if index % 2 == 0 {
                0
            } else {
                lines - CODE_SHOWN
            });
        }
    }
    fold_code(&mut blocks, |index| index % 2 == 0);
    let controls: Vec<_> = blocks
        .iter()
        .filter_map(|block| match block {
            Block::CodeFold(hidden) => Some(*hidden),
            _ => None,
        })
        .collect();
    assert_eq!(controls, expected);
    assert!(matches!(blocks.first(), Some(Block::Rule)));
    assert_eq!(
        blocks
            .iter()
            .filter(|b| matches!(b, Block::CodeEnd))
            .count(),
        512
    );
    for (index, title) in blocks
        .iter()
        .filter_map(|block| match block {
            Block::CodeHeader(_, title) => Some(title),
            _ => None,
        })
        .enumerate()
    {
        assert_eq!(title, &index.to_string());
    }
}

fn paragraph(block: &Block) -> String {
    let Block::Paragraph(runs, _) = block.content() else {
        panic!("Expected paragraph")
    };
    runs.iter().map(|run| run.text.as_str()).collect()
}

#[test]
fn ordered_nested_and_task_lists_keep_structure_outside_selectable_body_bytes() {
    let blocks = markdown(
        "100. First ordered\n101. Second ordered\n     - Nested bullet\n       - Deep bullet\n\n- [ ] Pending\n- [x] Done\n",
    );
    assert_eq!(
        blocks.iter().map(paragraph).collect::<Vec<_>>(),
        [
            "First ordered",
            "Second ordered",
            "Nested bullet",
            "Deep bullet",
            "Pending",
            "Done"
        ]
    );
    let markers: Vec<_> = blocks
        .iter()
        .map(|block| block.markup().unwrap().markers.last().unwrap().kind)
        .collect();
    assert_eq!(
        markers,
        [
            MarkerKind::Ordered(100),
            MarkerKind::Ordered(101),
            MarkerKind::Bullet(false),
            MarkerKind::Bullet(true),
            MarkerKind::Task(false),
            MarkerKind::Task(true)
        ]
    );
    assert_eq!(blocks[2].markup().unwrap().path.len(), 2);
    assert_eq!(blocks[3].markup().unwrap().path.len(), 3);
    assert_eq!(block_gap(&blocks[0], &blocks[1]), ITEM_GAP);
    assert_eq!(block_gap(&blocks[1], &blocks[2]), ITEM_GAP);
    assert_eq!(block_gap(&blocks[3], &blocks[4]), GAP);

    let blocks = markdown("1. > List then quote\n\n> 1. Quote then list\n");
    assert_eq!(blocks.len(), 2);
    assert!(matches!(
        &blocks[0].markup().unwrap().path[..],
        [Indent::List { .. }, Indent::Quote { .. }]
    ));
    assert!(matches!(
        &blocks[1].markup().unwrap().path[..],
        [Indent::Quote { .. }, Indent::List { .. }]
    ));
    assert_eq!(paragraph(&blocks[0]), "List then quote");
    assert_eq!(paragraph(&blocks[1]), "Quote then list");
    let blocks = markdown("> Quote paragraph\n>\n> 1. First list inside the quote\n");
    assert_eq!(block_gap(&blocks[0], &blocks[1]), GAP);
    assert_eq!(blocks[1].markup().unwrap().inner_before, GAP);
    assert_eq!(blocks[1].markup().unwrap().before, Some(0.));
}

#[test]
fn soft_and_hard_breaks_preserve_one_paragraph_and_heading_and_quote_margins() {
    let (blocks, ranges) = markdown_with_ranges(
        "alpha\nbeta  \ngamma\n\n# Heading\n\nAfter heading\n\n> First quote\n>\n> Second quote\n",
    );
    assert_eq!(blocks.len(), 5);
    assert_eq!(paragraph(&blocks[0]), "alpha\nbeta\ngamma");
    assert_eq!(ranges[0], (1, 3));
    // A heading stands closer to what it opens than to what it ends.
    let (above, below) = heading_room(heading_size(1));
    assert_eq!(block_gap(&blocks[0], &blocks[1]), above);
    assert_eq!(block_gap(&blocks[1], &blocks[2]), below);
    assert_eq!(block_gap(&blocks[2], &blocks[3]), GAP);
    let second = blocks[4].markup().unwrap();
    assert_eq!(second.continuing, 1);
    assert_eq!(second.inner_before, GAP);
    assert_eq!(second.before, Some(0.));
}

#[test]
fn structured_code_tables_and_prepared_blocks_keep_source_ranges_and_send_metadata() {
    let text = "> 100. **Quoted ordered**\n>\n>      ```rust\n>      let answer = 1;\n>      ```\n>\n>      | Left | Right |\n>      | :--- | ---: |\n>      | first | last |\n";
    let (blocks, ranges) = markdown_with_ranges(text);
    assert_eq!(blocks.len(), ranges.len());
    assert!(blocks.iter().any(|block| matches!(block.content(), Block::CodeHeader(language, body) if language == "rust" && body == "let answer = 1;\n")));
    assert_eq!(
        blocks
            .iter()
            .filter(|block| matches!(block.content(), Block::Table(..)))
            .count(),
        2
    );
    for (block, (first, last)) in blocks.iter().zip(&ranges) {
        assert!(matches!(
            &block.markup().unwrap().path[..],
            [Indent::Quote { .. }, Indent::List { .. }]
        ));
        assert!(*first >= 1 && *last >= *first && *last <= 9);
        if matches!(block.content(), Block::Table(..)) {
            assert!(block.markup().unwrap().table.is_some());
        }
    }
    let prepared = prepare(ItemKind::AgentMessage {
        text: text.into(),
        streaming: false,
    });
    let localized: Vec<_> = prepared.into_iter().map(localize).collect();
    assert_eq!(
        localized.iter().map(signature).collect::<Vec<_>>(),
        blocks.iter().map(signature).collect::<Vec<_>>()
    );
}

#[test]
fn settled_requests_keep_the_choice_or_the_answers() {
    let request = |body: serde_json::Value, resolution: serde_json::Value| {
        serde_json::from_value::<arco_proto::InteractionRequest>(serde_json::json!({
            "requestId":"r","callId":null,"title":"Run tests","detail":null,
            "body":body,"resolution":resolution
        }))
        .unwrap()
    };
    let permission = serde_json::json!({"type":"permission","options":[
            {"id":"no","label":"Reject","kind":"reject_once"}]});
    assert_eq!(
        resolved_request(&request(
            permission,
            serde_json::json!({"type":"selected","optionId":"no"})
        )),
        "Run tests · You chose: Reject"
    );
    let questions = serde_json::json!({"type":"questions","questions":[]});
    assert_eq!(
        resolved_request(&request(
            questions.clone(),
            serde_json::json!({"type":"answered","answers":{"q":["Yes","Later"]}})
        )),
        "Run tests · Answered: Yes, Later"
    );
    assert_eq!(
        resolved_request(&request(questions, serde_json::Value::Null)),
        "Run tests"
    );
}

#[test]
fn web_images_open_from_their_caption_and_plan_steps_show_their_status() {
    let blocks = markdown("![chart](https://example.com/a.png)");
    assert!(blocks.iter().any(|block| matches!(
        block.content(),
        Block::Paragraph(runs, _) if runs.iter().any(|run| run.text == "[chart]"
            && run.link.as_deref() == Some("https://example.com/a.png"))
    )));
    let plan = prepare(ItemKind::Plan {
        entries: serde_json::from_value(serde_json::json!([
            {"content":"Read","status":"completed"},
            {"content":"Fix","status":"in_progress"},
            {"content":"Test","status":"pending"}
        ]))
        .unwrap(),
    });
    let notes: Vec<_> = plan
        .iter()
        .filter_map(|block| match block {
            Block::Note(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(notes, ["✓ Read", "● Fix", "○ Test"]);
    let file = prepare(ItemKind::user(vec![ContentBlock::File {
        path: r"C:\work\notes\plan.md".into(),
        name: None,
    }]));
    assert!(matches!(&file[0], Block::Note(name) if name == "plan.md"));
    let saved = prepare(ItemKind::user(vec![ContentBlock::Image {
        mime_type: "image/png".into(),
        data: None,
        uri: Some("C:/work/shot.png".into()),
    }]));
    assert!(matches!(&saved[0], Block::InlineImage { path, .. } if path == "C:/work/shot.png"));
}

#[test]
fn inline_code_links_only_unambiguous_file_paths_in_conversations() {
    let source = r"`C:\repo\设计 文档\api_v2.md` `src/lib.rs:24:5` `/tmp/report.md#L7` [`docs/a.md`](actual.md)";
    let check = |blocks: &[Block]| {
        let Block::Paragraph(runs, _) = blocks[0].content() else {
            panic!()
        };
        let targets: Vec<_> = runs
            .iter()
            .filter(|r| r.code)
            .map(|r| r.link.as_deref().unwrap())
            .collect();
        assert_eq!(
            targets,
            [
                r"C:\repo\设计 文档\api_v2.md",
                "src/lib.rs:24:5",
                "/tmp/report.md#L7",
                "actual.md"
            ]
        );
    };
    check(&markdown(source));
    check(&markdown_stream(source).0);
    check(
        &history_markdown(source)
            .into_iter()
            .map(localize)
            .collect::<Vec<_>>(),
    );
    let review = markdown_with_ranges(source).0;
    assert!(matches!(review[0].content(), Block::Paragraph(runs, _) if runs[0].link.is_none()));
    for code in [
        "x.y",
        "a / b",
        "v1.0",
        "cargo test",
        "cat docs/report.md",
        r"git diff -- src\lib.rs",
        "https://example.org/a.md",
        r"\\host\share\a.md",
        "//host/share/a.md",
        "file://host/share/a.md",
        "file:///%2Fhost/share/a.md",
        "docs/*.md",
        "src/a.rs --help",
        "docs/",
        "javascript:alert(1)",
        "foo::bar/baz.rs",
    ] {
        assert_eq!(links::code_file(code), None, "{code}");
    }
    let literal = r"C:\docs\100%20real.md";
    let url = links::code_file("file:///C:/docs/Client%20design.md#L2").unwrap();
    assert_eq!(
        local_file(&url),
        Some(("C:/docs/Client design.md".into(), Some(2)))
    );
    assert_eq!(
        local_file(&links::code_file(literal).unwrap()),
        Some((literal.into(), None))
    );
}

#[test]
fn file_links_split_into_the_file_its_name_and_its_lines() {
    assert_eq!(
        file_link("src/a.rs#L24-L27"),
        Some(("src/a.rs", Some("24-L27")))
    );
    assert_eq!(file_link("src/a.rs#L24C3"), Some(("src/a.rs", Some("24"))));
    assert_eq!(
        file_link("src/a.rs:24-27"),
        Some(("src/a.rs", Some("24-27")))
    );
    assert_eq!(file_link("src/a.rs:24:5"), Some(("src/a.rs", Some("24"))));
    assert_eq!(
        file_link(r"C:\repo\src\a.rs:9"),
        Some((r"C:\repo\src\a.rs", Some("9")))
    );
    assert_eq!(
        file_link(r"C:\repo\Dockerfile"),
        Some((r"C:\repo\Dockerfile", None))
    );
    check_link_formats()
}

fn check_link_formats() {
    assert_eq!(
        file_link("file:///C:/repo/a.md"),
        Some(("C:/repo/a.md", None))
    );
    for web in [
        "https://example.com/a.rs",
        "mailto:a@b.c",
        "#section",
        "",
        "docs/",
    ] {
        assert_eq!(file_link(web), None, "{web}");
    }
    assert_eq!(
        local_file("file:///C:/work/My%20File.md"),
        Some(("C:/work/My File.md".into(), None))
    );
    assert_eq!(
        local_file("file:///home/me/a.rs#L7"),
        Some(("/home/me/a.rs".into(), Some(7)))
    );
    assert_eq!(
        local_file("src/a.rs:24:5"),
        Some(("src/a.rs".into(), Some(24)))
    );
    assert_eq!(
        local_file("src/a.rs#L24-L27"),
        Some(("src/a.rs".into(), Some(24)))
    );
    assert_eq!(local_file("#anchor"), None);
    assert_eq!(local_file("vscode:extension/x"), None);
    assert_eq!(file_link_label("src/a.rs:24", "src/a.rs"), "a.rs");
    assert_eq!(file_link_label(r"C:\repo\a.rs", r"C:\repo\a.rs"), "a.rs");
    assert_eq!(file_link_label("the parser", "src/a.rs"), "the parser");
    assert_eq!(label_lines("a.rs:24-27"), Some("24-27"));
    assert_eq!(lines_text("24-L27"), "24-27");
    assert_eq!(label_lines("see a.rs:24"), None);
    assert_eq!(crate::assets::file_icon_name("src/a.rs", true), "rust");
    assert_eq!(
        crate::assets::file_icon_name("docker/Dockerfile", true),
        "docker"
    );
    assert_eq!(
        crate::assets::file_icon_name("notes.unknownext", true),
        "file"
    );
    assert_eq!(
        crate::assets::file_icon_name("Cargo.toml", false),
        "toml_light"
    );
}

#[test]
fn source_ranges_preserve_rendered_blocks_and_reference_links() {
    for (text, range) in [
        ("# Heading\n", (1, 1)),
        ("alpha\nbeta\n", (1, 2)),
        ("```rs\nlet value = 1;\n```\n", (1, 3)),
        ("| a | b |\n| - | - |\n| c | d |\n", (1, 3)),
        ("![preview](pic.png)\n", (1, 1)),
        ("[link][id]\n\n[id]: notes.md\n", (1, 1)),
        ("- first\n- second\n", (1, 2)),
    ] {
        let original = markdown(text);
        let (blocks, ranges) = markdown_with_ranges(text);
        assert_eq!(
            blocks.iter().map(signature).collect::<Vec<_>>(),
            original.iter().map(signature).collect::<Vec<_>>()
        );
        assert!(!blocks.is_empty());
        assert_eq!(ranges, vec![range; blocks.len()], "{text}");
    }
    let (blocks, ranges) = markdown_with_ranges(
        "# 标题\r\n\r\nfirst\r\nsecond\r\n\r\n[link][id]\r\n\r\n[id]: notes.md\r\n",
    );
    assert_eq!(ranges, [(1, 1), (3, 4), (6, 6)]);
    assert!(
        matches!(&blocks[2], Block::Paragraph(runs, _) if runs.iter().any(|run| run.link.as_deref() == Some("notes.md")))
    );
}

#[test]
fn only_a_closed_mermaid_fence_in_a_settled_answer_becomes_one_diagram() {
    let flow = "flowchart LR\n  A[开始] --> B{检查}\n  B -->|是| C[完成]\n";
    let settled = |text: &str| markdown(text).iter().map(signature).collect::<Vec<_>>();
    let blocks = settled(&format!("Before\n\n```mermaid\n{flow}```\n\nAfter"));
    assert_eq!(blocks.len(), 3, "{blocks:?}");
    assert!(blocks[0].starts_with("paragraph:") && blocks[0].contains("Before"));
    assert_eq!(blocks[1], format!("diagram:{flow}"));
    assert!(blocks[2].starts_with("paragraph:") && blocks[2].contains("After"));
    // A tilde fence with an info string after the name, and a longer closing fence.
    assert_eq!(
        settled(&format!("~~~ Mermaid title\n{flow}~~~~\n")),
        [format!("diagram:{flow}")]
    );
    // Inside a list item the diagram keeps the item's marker and indentation.
    let listed = markdown(&format!(
        "1. Step\n\n   ```mermaid\n   {}   ```\n",
        "graph TD\n   A-->B\n"
    ));
    let Some(Block::Markup { layout, block }) = listed.last() else {
        panic!("A listed diagram keeps its container layout")
    };
    assert!(!layout.path.is_empty());
    assert!(matches!(&**block, Block::Diagram(source) if source == "graph TD\nA-->B\n"));

    // An open fence is still being written, so it stays code; so do other languages, an empty
    // diagram, a reviewed document and the streaming projection.
    for text in [
        format!("```mermaid\n{flow}"),
        format!("```mermaid\n{flow}    ```\n"),
        format!("```rust\n{flow}```\n"),
        "```mermaid\n```\n".to_owned(),
    ] {
        let blocks = settled(&text);
        assert!(
            blocks.iter().all(|block| !block.starts_with("diagram:")),
            "{text:?}"
        );
        assert!(blocks[0].starts_with("code:"), "{text:?}");
    }
    let closed = format!("```mermaid\n{flow}```\n");
    let (reviewed, _) = markdown_with_ranges(&closed);
    assert!(
        matches!(reviewed[0].content(), Block::CodeHeader(language, _) if language == "mermaid")
    );
    let (streamed, _) = markdown_stream(&closed);
    assert!(
        matches!(streamed[0].content(), Block::CodeHeader(language, _) if language == "mermaid")
    );
    let long = format!(
        "```mermaid\nflowchart LR\n{}```\n",
        "  A --> B\n".repeat(crate::diagrams::MAX_SOURCE / 10)
    );
    assert!(matches!(
        markdown(&long)[0].content(),
        Block::CodeHeader(..)
    ));
}

#[test]
fn fence_closure_matches_the_opening_fence() {
    let closed = |text: &str| fence_closed(text, &(0..text.len()));
    assert!(closed("```mermaid\nA\n```"));
    assert!(closed("````\nA\n`````\n\n"));
    assert!(closed("> ```\n> A\n> ```\n"));
    assert!(!closed("```mermaid\nA\n"));
    assert!(
        !closed("````\nA\n```\n"),
        "a shorter fence does not close a longer one"
    );
    assert!(!closed("```\nA\n~~~\n"), "tildes do not close backticks");
    assert!(
        !closed("```\nA\n``` trailing\n"),
        "a closing fence has no info string"
    );
    assert!(!closed("```"));
}
