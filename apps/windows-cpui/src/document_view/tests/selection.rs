use super::*;

#[test]
fn right_click_copies_user_and_assistant_messages_together() {
    let mut page = fixture("Temporary", 15., false);
    let mut user = agent(1, "");
    user.kind = ItemKind::user(vec![arco_proto::ContentBlock::Text {
        text: "Check this".into(),
    }]);
    page.conversation.timeline.set(user);
    page.conversation.timeline.set(agent(2, "**Reply** here"));
    let mut d = render(page, 680., 1., 1.);
    let a = bounds(&d, "Check this");
    let b = bounds(&d, "Reply here");
    let start = (a.x0 as f32 + 0.1, ((a.y0 + a.y1) * 0.5) as f32);
    let end = (b.x1 as f32 - 1., ((b.y0 + b.y1) * 0.5) as f32);
    let copied = d.drag_copy_menu(start, end, (start.0 + 5., start.1), "Copy");
    assert_eq!(copied.as_deref(), Some("Check this\nReply here"));
}

#[test]
fn right_click_copies_an_entire_paragraph_and_selected_link_text() {
    let mut d = render(
        fixture(
            "首段\n\n查看 [example](https://example.org) 文档\n\n末段",
            16.,
            false,
        ),
        680.,
        1.25,
        1.,
    );
    let link = crate::test_driver::center(&d.node(Role::Link, "example"));
    let r = bounds(&d, "查看 example 文档");
    let y = ((r.y0 + r.y1) * 0.5) as f32;
    assert_eq!(
        d.drag_copy_menu((r.x0 as f32 + 0.1, y), (r.x1 as f32 - 1., y), link, "Copy")
            .as_deref(),
        Some("查看 example 文档")
    );
}

#[test]
fn right_click_copies_between_two_messages_in_reverse() {
    let mut page = fixture("First message", 15., false);
    page.conversation
        .timeline
        .set(agent(2, "**Second** message"));
    let mut d = render(page, 680., 1., 1.);
    let a = bounds(&d, "First message");
    let b = bounds(&d, "Second message");
    let start = (b.x1 as f32 - 1., ((b.y0 + b.y1) * 0.5) as f32);
    let end = (a.x0 as f32 + 0.1, ((a.y0 + a.y1) * 0.5) as f32);
    assert_eq!(
        d.drag_copy_menu(start, end, (end.0 + 4., end.1), "Copy")
            .as_deref(),
        Some("First message\nSecond message")
    );
}

#[test]
fn right_click_copies_one_chinese_character_in_rich_chat() {
    let mut d = render(fixture("支付**测试**完成", 16., false), 680., 1., 1.);
    let r = bounds(&d, "支付测试完成");
    let x = r.x0 as f32;
    let y = ((r.y0 + r.y1) * 0.5) as f32;
    assert_eq!(
        d.drag_copy_menu((x + 0.1, y), (x + 16., y), (x + 6., y), "Copy")
            .as_deref(),
        Some("支")
    );
}

#[test]
fn right_click_copies_across_prose_and_highlighted_code() {
    let mut d = render(
        fixture(
            "**Before** changes\n\n```rust\nlet x = 1;\nlet y = 2;\n```",
            15.,
            false,
        ),
        680.,
        1.,
        1.,
    );
    let r = bounds(&d, "Before changes");
    let last = bounds(&d, "let y = 2;");
    let y = ((last.y0 + last.y1) * 0.5) as f32;
    let actual = d.drag_copy_menu(
        (r.x0 as f32 + 0.1, ((r.y0 + r.y1) * 0.5) as f32),
        (last.x1 as f32 - 1., y),
        (last.x0 as f32 + 9., y),
        "Copy",
    );
    assert_eq!(
        actual.as_deref(),
        Some("Before changes\nlet x = 1;\nlet y = 2;")
    );
}

#[test]
fn numbered_document_rows_stay_readable_in_light_dark_and_narrow_views() {
    let source = "073 h1 4 快照与空间回收\n074 h2 4.1 快照构建与增量合并\n075 p 第一版设计依赖后台分片合并，第二版在 Vault 中引入 `SnapshotBuilder`，通过重读只读快照与切点前增量生成新快照，不阻塞在线写入。\n076 img 图 B08　按时间轴从右向左看，后台快照构建与前台写入并行。\n077.00 table 改动点 | 第一版设计 | 第二版设计\n077.01 table 整理触发方式 | 环形缓冲区 | 增量达到配置上限后开始合并\n077.02 table 一致性数据源 | 读取旧快照 | 重读快照并合并切点前的增量\n077.03 table 发布时机 | 直接替换 | 校验通过后再更新 `offset`\n078 h3 切点选择与原子发布\n079 p 复制完成后发布新快照。若提交失败，保留旧索引并记录原因。\n\n- 先校验文件和元数据\n- 再回收已标记为 `retired` 的文件";
    for (width, dark) in [(800., false), (780., true), (420., false)] {
        let d = render(fixture(source, 14., dark), width, 1.25, 1.);
        crate::render_tests::save(
            &d.r,
            &format!("reading-{}-{width}", if dark { "dark" } else { "light" }),
        );
        assert!(d.app.rows.len() >= 12);
        for pair in d.app.rows.windows(2) {
            assert!(pair[1].1.y >= pair[0].1.y + pair[0].1.h - 1., "{:?}", pair);
        }
    }
}

#[test]
fn document_multiclick_keeps_words_and_blocks_until_drag_and_ends_offscreen() {
    const TEXT: &str = "selection example";
    struct Sample {
        visible: bool,
        selection: Option<(cpui::SelectionRange, bool)>,
    }
    impl App for Sample {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if self.visible {
                ui.selection_block("multi", [1, 0, 0], |ui| {
                    ui.text(TEXT).w(320).selectable();
                });
            }
            self.selection = ui.document_selection("multi");
        }
    }
    let mut d = Driver::new(Sample {
        visible: true,
        selection: None,
    });
    let rect = d.first(Role::Label).bounds().unwrap();
    let at = (rect.x0 as f32 + 15., ((rect.y0 + rect.y1) * 0.5) as f32);
    let now = std::time::Instant::now();
    let check = |d: &mut Driver<Sample>, expected: &str, dragging| {
        d.frame();
        let (range, active) = d.app.selection.unwrap();
        assert_eq!(&TEXT[range.start.byte..range.end.byte], expected);
        assert_eq!(active, dragging);
    };
    for attempt in 1..=3 {
        d.ctx.input.time = Some(now + std::time::Duration::from_millis(100 * attempt));
        d.click_at(at);
        if attempt == 2 {
            check(&mut d, "selection", false);
        } else if attempt == 3 {
            check(&mut d, TEXT, false);
        }
    }
    (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
    d.ctx.input.time = Some(now + std::time::Duration::from_millis(400));
    d.frame();
    d.ctx.input.pointer = Some((at.0 + 1., at.1));
    check(&mut d, TEXT, true);
    d.ctx.input.pointer = Some((rect.x0 as f32, at.1));
    d.frame();
    d.frame();
    assert!(d.app.selection.is_none());
    d.ctx.input.pointer = Some((rect.x1 as f32 + 10., at.1));
    d.frame();
    check(&mut d, TEXT, true);
    d.app.visible = false;
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.app.visible = true;
    check(&mut d, TEXT, false);
}

#[test]
fn unwrapped_answer_code_scrolls_from_short_rows_and_keeps_adjacent_fences_independent() {
    let wide = "alpha12345 ".repeat(12) + "end";
    let source = format!(
        "Before\n\n```text\nshort first\n{wide}\n```\n\n```text\nshort second\n{wide} 2\n```\n\nAfter"
    );
    let mut page = fixture(&source, 15.5, false);
    page.conversation.product.prefs["codeWrap"] = json!(false);
    let mut driver = render(page, 360., 1., 1.);
    let initial = bounds(&driver, "short first");
    let long = bounds(&driver, &wide);
    near(initial.height(), long.height());
    let scroll = |driver: &mut Driver<Page>, label: &str, delta| {
        let row = bounds(driver, label);
        driver.ctx.input.pointer = Some((80., ((row.y0 + row.y1) * 0.5) as f32));
        driver.ctx.input.scroll_x = delta;
        for _ in 0..5 {
            driver.frame();
        }
    };
    scroll(&mut driver, "short first", 60.);
    let shifted = bounds(&driver, "short first");
    assert!(shifted.x0 < initial.x0 - 10.);
    near(shifted.x0, bounds(&driver, &wide).x0);
    near(initial.x0, bounds(&driver, "short second").x0);
    scroll(&mut driver, "short second", 40.);
    near(shifted.x0, bounds(&driver, "short first").x0);
    assert!(bounds(&driver, "short second").x0 < initial.x0 - 10.);
    let before = bounds(&driver, "Before");
    let after = bounds(&driver, "After");
    driver.ctx.input.pointer = Some((
        before.x0 as f32 + 0.1,
        ((before.y0 + before.y1) * 0.5) as f32,
    ));
    (driver.ctx.input.pressed, driver.ctx.input.down) = (true, true);
    driver.frame();
    driver.ctx.input.pointer = Some((after.x1 as f32 + 8., ((after.y0 + after.y1) * 0.5) as f32));
    driver.frame();
    (driver.ctx.input.released, driver.ctx.input.down) = (true, false);
    driver.frame();
    driver.ctx.input.keys.push(cpui::Key::Copy);
    let copied = driver
        .frame()
        .clipboard
        .or_else(|| driver.frame().clipboard);
    assert_eq!(
        copied,
        Some(format!(
            "Before\nshort first\n{wide}\nshort second\n{wide} 2\nAfter"
        ))
    );
    driver.app.conversation.product.prefs["codeWrap"] = json!(true);
    for _ in 0..5 {
        driver.frame();
    }
    assert!(bounds(&driver, &wide).height() > long.height() * 2.);
    near(initial.x0, bounds(&driver, "short first").x0);
}

#[test]
fn task_and_number_markers_follow_system_text_scale() {
    let source = "> Introduction\n>\n> - [x] 完成\n\n1. Numbered";
    let mut d = render(fixture(source, 18., false), 480., 1.25, 1.);
    for scale in [1.5, 1.] {
        d.ctx.set_system_text_scale(scale);
        for _ in 0..3 {
            d.frame();
        }
        let task = bounds(&d, "完成");
        let check = d.node(Role::Image, "☑").bounds().unwrap();
        near((check.y0 + check.y1) / 2., (task.y0 + task.y1) / 2.);
        let body = bounds(&d, "Numbered");
        let marker = bounds(&d, "1.");
        near(marker.y0, body.y0);
        near(marker.height(), body.height());
        near(
            body.x0 - marker.x1,
            f64::from(d.ctx.theme().text_size(18.) * NUMBER_GAP),
        );
    }
}

#[test]
fn wide_numbers_clear_the_quote_bar_and_align_continuation_rows() {
    let source = "123456789. Outer\n\n> Quote\n>\n> 100. Inner\n>\n>      Continuation";
    let d = render(fixture(source, 15.5, false), 320., 1.25, 1.);
    let outer = bounds(&d, "123456789.");
    assert!(outer.x0 >= 0.);
    near(outer.height(), bounds(&d, "Outer").height());
    let quoted = bounds(&d, "Quote");
    let inner = bounds(&d, "100.");
    assert!(inner.x0 >= quoted.x0 - 1.);
    near(bounds(&d, "Inner").x0, bounds(&d, "Continuation").x0);
}

#[test]
fn narrow_quotes_keep_the_task_marker_and_its_continuation_aligned() {
    let source = "> > > > > > - [x] Done\n> > > > > >\n> > > > > >   More";
    let mut d = render(fixture(source, 18., false), 240., 1., 1.);
    for scale in [1., 1.5] {
        d.ctx.set_system_text_scale(scale);
        for _ in 0..3 {
            d.frame();
        }
        let done = bounds(&d, "Done");
        let check = d.node(Role::Image, "☑").bounds().unwrap();
        assert!(check.x1 < done.x0);
        near(done.x0, bounds(&d, "More").x0);
        let right = 240. - crate::conversation_view::ROW_PAD;
        assert!(done.x0 + f64::from(6. * d.ctx.theme().text_size(18.)) <= f64::from(right) + 1.);
    }
}

#[test]
fn quoted_list_body_keeps_its_number_when_outer_quotes_fill_the_indent() {
    let source = "> > > > > > 1. > One\n> > > > > >    >\n> > > > > >    > Two";
    for (width, inner_quote) in [(240., 0.), (400., 16.)] {
        let d = render(fixture(source, 18., false), width, 1., 1.);
        let marker = bounds(&d, "1.");
        let one = bounds(&d, "One");
        near(one.x0 - marker.x1, 18. * 0.6667 + inner_quote);
        near(one.x0, bounds(&d, "Two").x0);
    }
}

#[test]
fn list_markers_quotes_and_paragraph_rhythm_keep_real_geometry_and_cross_block_copy() {
    const SOURCE: &str = "Reference paragraph\n\n100. First ordered body\n101. Second ordered body\n     - Nested bullet body\n       - Deep bullet body\n\nBetween lists\n\n111. Third ordered body\n\n> First quote paragraph\n>\n> Second quote paragraph\n>\n> 1. Quoted list body\n";
    for (width, dpi, zoom, size, dark) in [
        (900., 1., 1., 14., false),
        (320., 1.25, 1., 15.5, false),
        (720., 1.25, 1.5, 15.5, true),
    ] {
        let mut d = render(fixture(SOURCE, size, dark), width, dpi, zoom);
        let reference = bounds(&d, "Reference paragraph");
        let first = bounds(&d, "First ordered body");
        let second = bounds(&d, "Second ordered body");
        let nested = bounds(&d, "Nested bullet body");
        let deep = bounds(&d, "Deep bullet body");
        for (label, body) in [
            ("100.", first),
            ("101.", second),
            ("111.", bounds(&d, "Third ordered body")),
        ] {
            let marker = bounds(&d, label);
            near(marker.height(), f64::from(size * 1.625));
            near(marker.y0, body.y0);
            // Numbers end 1.2 em into a 1.8667 em indent.
            near(body.x0 - marker.x1, f64::from(size * 0.6667));
            near(body.x0 - reference.x0, f64::from(size * 1.8667));
        }
        near(nested.x0 - first.x0, f64::from(size * 1.7333));
        near(deep.x0 - nested.x0, f64::from(size * 1.7333));
        let (gap, item) = (f64::from(typography::GAP), f64::from(typography::ITEM_GAP));
        near(first.y0 - reference.y1, gap);
        near(second.y0 - first.y1, item);
        near(nested.y0 - second.y1, item);
        let quote = bounds(&d, "First quote paragraph");
        let quote_next = bounds(&d, "Second quote paragraph");
        near(quote.x0 - reference.x0, 16.);
        near(quote_next.y0 - quote.y1, gap);
        let quoted_list = bounds(&d, "Quoted list body");
        near(quoted_list.x0 - quote.x0, f64::from(size * 1.8667));
        near(quoted_list.y0 - quote_next.y1, gap);
        let image = d.r.snapshot();
        let scale = f64::from(dpi * zoom);
        let y = (((quote.y1 + quote_next.y0) / 2.) * scale).round() as usize;
        let pixel = |x: f64| image.pixels[y * image.width as usize + (x * scale).floor() as usize];
        assert_ne!(
            pixel(reference.x0 + 1.),
            pixel(reference.x0 + 4.),
            "The quote border must continue across its paragraph gap"
        );
        let header = d.node(Role::Button, "Header neighbor").bounds().unwrap();
        near(reference.y0 - header.y1, 16.);
        let footer = d.node(Role::Button, "Footer neighbor").bounds().unwrap();
        assert!(footer.y0 >= quoted_list.y1 && footer.x1 <= f64::from(width / zoom) + 0.5);
        d.ctx.input.pointer = Some((first.x0 as f32 + 0.1, ((first.y0 + first.y1) / 2.) as f32));
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pointer = Some((second.x1 as f32 + 8., ((second.y0 + second.y1) / 2.) as f32));
        copy_list_text(d);
    }
}

fn copy_list_text(mut d: crate::test_driver::Driver<Page>) {
    d.frame();
    (d.ctx.input.released, d.ctx.input.down) = (true, false);
    d.frame();
    d.ctx.input.keys.push(cpui::Key::Copy);
    assert_eq!(
        d.frame()
            .clipboard
            .or_else(|| d.frame().clipboard)
            .as_deref(),
        Some("First ordered body\nSecond ordered body")
    );
}

#[test]
fn inline_code_is_the_original_visible_chip_in_light_and_dark_themes() {
    // A wash of the text's own ink. The muted token is nearly the page color in light themes.
    let distance = |a: u32, b: u32| {
        (0..3)
            .map(|channel| ((a >> (8 * channel)) & 255).abs_diff((b >> (8 * channel)) & 255))
            .sum::<u32>()
    };
    for dark in [false, true] {
        let d = render(fixture("`chip` and prose", 14., dark), 600., 1., 1.);
        let label = bounds(&d, "chip and prose");
        let image = d.r.snapshot();
        let pixel = |x: f64, y: f64| image.pixels[y as usize * image.width as usize + x as usize];
        let middle = (label.y0 + label.y1) / 2.;
        let page = pixel(label.x1 - 2., middle);
        // Inside the chip's 4-pixel padding, before the first glyph.
        let chip = pixel(label.x0 + 1.5, middle);
        assert!(
            distance(chip, page) >= 30,
            "dark={dark}: the chip must stand out from the page: chip={chip:06x}, page={page:06x}"
        );
        assert!(
            distance(chip, page) <= 120,
            "dark={dark}: the chip stays a quiet tint: chip={chip:06x}, page={page:06x}"
        );
    }
}
