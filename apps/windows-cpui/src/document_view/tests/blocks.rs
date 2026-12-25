use super::*;

#[test]
fn code_blocks_are_framed_cards_that_close_under_their_end_or_fold_control() {
    // A 1-pixel `--border` frame with round corners around a `--muted` surface. Each row of the
    // block draws its part of it.
    let short = "```rust\nlet framed = 1;\n```\n\nAfter code".to_owned();
    let long: String = (1..=30).map(|n| format!("let line_{n} = {n};\n")).collect();
    let folded = format!("```rust\n{long}```\n\nAfter code");
    for (source, width, dpi, dark) in [
        (&short, 900., 1., false),
        (&short, 720., 1.25, true),
        (&folded, 900., 1., false),
        (&folded, 720., 1.25, true),
    ] {
        let d = render(fixture(source, 14., dark), width, dpi, 1.);
        let id = format!("dark={dark} dpi={dpi} folded={}", source == &folded);
        let palette = assets::current_palette();
        let token = |name: &str| {
            let color = assets::color(&palette[name]);
            [color.r, color.g, color.b].map(|c| (c * 255.).round() as i32)
        };
        let (border, surface, page) = (token("border"), token("muted"), token("background"));
        let image = d.r.snapshot();
        let scale = f64::from(dpi);
        let pixel = |x: f64, y: f64| {
            let (x, y) = ((x * scale).floor() as usize, (y * scale).floor() as usize);
            let value = image.pixels[y * image.width as usize + x];
            [(value >> 16) & 255, (value >> 8) & 255, value & 255].map(|c| c as i32)
        };
        let distance =
            |a: [i32; 3], b: [i32; 3]| (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap();
        let expect = |x: f64, y: f64, color: [i32; 3], what: &str| {
            let actual = pixel(x, y);
            assert!(
                distance(actual, color) <= 3,
                "{id}: {what} at ({x}, {y}) is {actual:?}, expected {color:?}"
            );
        };
        check_code_edges(&d, &id, source == &folded, &expect, border, surface, page);
    }
}

type Pixel = [i32; 3];
fn check_code_edges(
    d: &Driver<Page>,
    id: &str,
    folded: bool,
    expect: &impl Fn(f64, f64, Pixel, &str),
    border: Pixel,
    surface: Pixel,
    page: Pixel,
) {
    use crate::document::Block;
    let rows = &d.app.conversation.timeline.rows;
    let parts = |found: fn(&Block) -> bool| {
        rows.iter()
            .filter(|row| found(row.block.content()))
            .map(|row| row.part)
            .collect::<Vec<_>>()
    };
    let rect = |part| code_rect(d, id, part);
    let header = rect(parts(|block| matches!(block, Block::CodeHeader(..)))[0]);
    let end = rect(parts(|block| matches!(block, Block::CodeEnd))[0]);
    let lines = parts(|block| matches!(block, Block::Highlighted(_)));
    let folds = parts(|block| matches!(block, Block::CodeFold(_)));
    // Rows are inset by the same on both sides, as the composer is.
    let inset = f64::from(crate::conversation_view::ROW_PAD);
    let (left, right) = (
        f64::from(header.x) + inset,
        f64::from(header.right()) - inset,
    );
    let center = (left + right) / 2.;
    let copy = d
        .node(
            Role::Button,
            &assets::text(&d.app.conversation.product.prefs, "common.copy"),
        )
        .bounds()
        .unwrap();
    // The copy button is centered in the 34-pixel strip under the top edge.
    let strip = (copy.y0 + copy.y1) / 2.;
    expect(center, strip - 17.5, border, "top edge");
    expect(center, f64::from(end.bottom()) - 0.5, border, "bottom edge");
    expect(left + 6., strip, surface, "header surface");
    expect(center, f64::from(end.y) + 4., surface, "end surface");
    check_code_sides(
        &rect,
        &lines,
        &folds,
        strip,
        (left, right),
        expect,
        (border, page),
    );
    check_code_surfaces(
        &rect,
        &lines,
        &folds,
        id,
        (left, end),
        expect,
        (folded, surface),
    );
}
fn code_rect(d: &Driver<Page>, id: &str, part: usize) -> cpui::Rect {
    d.app
        .rows
        .iter()
        .find(|(key, _)| *key == (1, part))
        .unwrap_or_else(|| panic!("{id}: no row {part}"))
        .1
}
fn check_code_surfaces(
    rect: &impl Fn(usize) -> cpui::Rect,
    lines: &[usize],
    folds: &[usize],
    id: &str,
    (left, end): (f64, cpui::Rect),
    expect: &impl Fn(f64, f64, Pixel, &str),
    (folded, surface): (bool, Pixel),
) {
    let first = rect(lines[0]);
    expect(
        left + 5.,
        f64::from(first.y + first.h / 2.),
        surface,
        "line surface",
    );
    if folded {
        assert_eq!((lines.len(), folds.len()), (12, 1), "{id}");
        let fold = rect(folds[0]);
        expect(
            left + 4.,
            f64::from(fold.y + fold.h / 2.),
            surface,
            "fold surface",
        );
        assert!(
            end.y >= fold.bottom() - 0.5,
            "{id}: the frame closes below the fold control: fold={fold:?}, end={end:?}"
        );
    } else {
        assert_eq!((lines.len(), folds.len()), (1, 0), "{id}");
    }
}
fn check_code_sides(
    rect: &impl Fn(usize) -> cpui::Rect,
    lines: &[usize],
    folds: &[usize],
    strip: f64,
    (left, right): (f64, f64),
    expect: &impl Fn(f64, f64, Pixel, &str),
    (border, page): (Pixel, Pixel),
) {
    let mut sides = vec![("header", strip)];
    for (name, part) in [
        ("first line", lines[0]),
        ("last line", *lines.last().unwrap()),
    ]
    .into_iter()
    .chain(folds.first().map(|fold| ("fold control", *fold)))
    {
        let row = rect(part);
        sides.push((name, f64::from(row.y + row.h / 2.)));
    }
    for (name, y) in &sides {
        expect(left + 0.5, *y, border, &format!("{name} left edge"));
        expect(right - 0.5, *y, border, &format!("{name} right edge"));
        expect(left - 4., *y, page, &format!("{name} page outside"));
    }
}

#[test]
fn message_boundaries_heading_margins_and_work_rows_use_the_canonical_visible_predecessor() {
    let mut page = fixture("First paragraph\n\n# Heading\n\nAfter heading", 14., false);
    page.conversation.timeline.set(agent(2, "Second message"));
    let item = |ordinal: u64, kind| Item {
        id: ordinal.to_string(),
        ordinal,
        ts: None,
        turn_id: None,
        kind,
    };
    for (ordinal, text) in [(3, "Work first"), (4, "Work second")] {
        page.conversation.timeline.set(item(
            ordinal,
            ItemKind::Notice {
                level: arco_proto::NoticeLevel::Error,
                text: text.into(),
                detail: None,
            },
        ));
    }
    page.conversation
        .timeline
        .set(agent(5, "Answer after work"));
    page.conversation.timeline.set(item(
        6,
        ItemKind::TurnEnd {
            stop_reason: arco_proto::StopReason::EndTurn,
            duration_ms: None,
            usage: None,
        },
    ));
    page.conversation.timeline.set(item(
        7,
        ItemKind::user(vec![arco_proto::ContentBlock::Text {
            text: "Next user".into(),
        }]),
    ));
    assert_vertical_spacing(page)
}

fn assert_vertical_spacing(page: Page) {
    let d = render(page, 900., 1.25, 1.);
    let first = bounds(&d, "First paragraph");
    let heading = bounds(&d, "Heading");
    let after = bounds(&d, "After heading");
    let (above, below) = typography::heading_room(typography::heading_size(1));
    near(heading.y0 - first.y1, f64::from(above));
    near(after.y0 - heading.y1, f64::from(below));
    near(bounds(&d, "Second message").y0 - after.y1, 16.);
    // Notices are one-line work rows: a 20-pixel label centered in a 28-pixel row.
    let inset = (28. - bounds(&d, "Work first").height()) / 2.;
    near(bounds(&d, "Work first").height(), 20.);
    near(
        bounds(&d, "Work first").y0 - bounds(&d, "Second message").y1,
        10. + inset,
    );
    near(
        bounds(&d, "Work second").y0 - bounds(&d, "Work first").y1,
        2. * inset,
    );
    near(
        bounds(&d, "Answer after work").y0 - bounds(&d, "Work second").y1,
        10. + inset,
    );
    let turn_end = d.app.rows.iter().find(|(key, _)| *key == (6, 0)).unwrap().1;
    near(f64::from(turn_end.h), 6.);
    let user = bounds(&d, "Next user");
    near(user.y0 - f64::from(turn_end.bottom()), 32.);
}

#[test]
fn agent_notices_stay_one_truncated_work_row_between_messages() {
    const WARNING: &str = "Under-development features enabled: standalone_web_search. Under-development features are incomplete and may behave unpredictably. To suppress this warning, set `suppress_unstable_features_warning = true` in C:\\Users\\example\\.codex\\config.toml.";
    for level in [
        arco_proto::NoticeLevel::Info,
        arco_proto::NoticeLevel::Warning,
        arco_proto::NoticeLevel::Error,
    ] {
        let mut page = fixture("", 14., false);
        page.conversation.timeline.set(Item {
            id: "1".into(),
            ordinal: 1,
            ts: None,
            turn_id: None,
            kind: ItemKind::user(vec![arco_proto::ContentBlock::Text {
                text: "Question before the notice".into(),
            }]),
        });
        page.conversation.timeline.set(Item {
            id: "notice".into(),
            ordinal: 2,
            ts: None,
            turn_id: None,
            kind: ItemKind::Notice {
                level,
                text: WARNING.into(),
                detail: None,
            },
        });
        page.conversation
            .timeline
            .set(agent(3, "Answer after the notice"));
        let d = render(page, 480., 1.25, 1.);
        let notice = bounds(&d, WARNING);
        near(notice.height(), 20.);
        assert!(notice.x1 <= 480.5, "{level:?} notice overflows: {notice:?}");
        let after = bounds(&d, "Answer after the notice");
        assert!(
            after.y0 > notice.y1 && after.y0 - notice.y1 < 16.,
            "{level:?} notice must not push the answer away: notice={notice:?}, answer={after:?}"
        );
    }
}

#[test]
fn expanded_work_preambles_measure_list_markers_with_the_actual_smaller_body_font() {
    let mut page = fixture("100. Preamble list body\n", 15.5, false);
    page.conversation.timeline.set(Item {
            id: "tool".into(), ordinal: 2, ts: None, turn_id: None,
            kind: ItemKind::ToolCall(serde_json::from_value(json!({"callId":"tool","kind":"execute","title":"Tool follows the preamble","status":"completed","content":[],"locations":[],"childThreadIds":[]})).unwrap()),
        });
    page.conversation
        .timeline
        .set(agent(3, "Final answer neighbor"));
    page.conversation.timeline.projection.expand(1);
    let d = render(page, 720., 1.25, 1.5);
    let marker = bounds(&d, "100.");
    let body = bounds(&d, "Preamble list body");
    near(marker.height(), 12. * 1.625);
    near(body.height(), 12. * 1.625);
    near(marker.y0, body.y0);
    near(body.x0 - marker.x1, 12. * 0.6667);
    assert!(bounds(&d, "Final answer neighbor").y0 > body.y1);
}

#[test]
fn incremental_container_tails_render_markers_highlighting_and_shared_partial_table_columns_before_a_canonical_refresh()
 {
    for (width, dpi, zoom, dark) in [(900., 1., 1., false), (720., 1.25, 1.5, true)] {
        let mut page = fixture("", 15.5, dark);
        let seed = format!("3. {}\n", "Seed context ".repeat(30));
        let mut item = agent(1, &seed);
        if let ItemKind::AgentMessage { streaming, .. } = &mut item.kind {
            *streaming = true;
        }
        page.conversation.timeline.set(item);
        let parsed = page.conversation.timeline.parsed_bytes();
        page.conversation
            .timeline
            .delta("1", "99. Second streaming body\n");
        assert_eq!(page.conversation.timeline.parsed_bytes(), parsed);
        let d = render(page, width, dpi, zoom);
        let marker = bounds(&d, "4.");
        let body = bounds(&d, "Second streaming body");
        near(body.x0 - marker.x1, 15.5 * 0.6667);
        near(marker.y0, body.y0);

        let mut page = fixture("", 15.5, dark);
        let seed = format!("> {}\n", "Seed context ".repeat(30));
        let mut item = agent(1, &seed);
        if let ItemKind::AgentMessage { streaming, .. } = &mut item.kind {
            *streaming = true;
        }
        page.conversation.timeline.set(item);
        let parsed = page.conversation.timeline.parsed_bytes();
        page.conversation.timeline.delta("1", "> ```rust\n> let value = 1;\n> ```\n> # Streaming title\n>\n> | Left | Right |\n> | --- | --- |\n> | first | last |\n");
        page.conversation
            .timeline
            .delta("1", "> | wider pending | tail");
        assert_eq!(page.conversation.timeline.parsed_bytes(), parsed);
        let d = render(page, width, dpi, zoom);
        verify_table_bounds(d);
    }
}

fn verify_table_bounds(mut d: crate::test_driver::Driver<Page>) {
    let header = bounds(&d, "Left");
    let committed = bounds(&d, "first");
    let partial = bounds(&d, "wider pending");
    near(header.x0, committed.x0);
    near(header.x1, committed.x1);
    near(header.x0, partial.x0);
    near(header.x1, partial.x1);
    let code = d
        .nodes()
        .into_iter()
        .find(|(_, node)| {
            node.role() == Role::Label
                && node
                    .value()
                    .is_some_and(|text| text.contains("let value = 1;"))
        })
        .unwrap()
        .1
        .bounds()
        .unwrap();
    assert!(code.y1 < header.y0);
    let heading = bounds(&d, "Streaming title");
    let title = f64::from(typography::heading_size(1) / typography::BODY);
    near(heading.height(), 15.5 * title * 1.38);
    assert!(heading.y0 > code.y1 && heading.y1 < header.y0);
    d.app.conversation.timeline.delta("1", " |\n");
    for _ in 0..3 {
        d.frame();
    }
    let committed_tail = bounds(&d, "wider pending");
    let resized_header = bounds(&d, "Left");
    near(committed_tail.x0, resized_header.x0);
    near(committed_tail.x1, resized_header.x1);
    assert!(bounds(&d, "tail").x0 >= committed_tail.x1);
}
