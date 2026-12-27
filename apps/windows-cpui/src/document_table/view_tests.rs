use super::*;
use crate::{inline_images, test_driver::Driver};
use cpui::{App, Context, Offscreen, Theme, accesskit::Role};

struct Page {
    blocks: Vec<Block>,
    math: Math,
    images: inline_images::Images,
    paint_rows: usize,
    virtualized: bool,
    top: Option<usize>,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&serde_json::json!({}), ui.theme().is_dark());
        ui.column().w_fill().children(|ui| {
            if self.virtualized {
                let list = ui
                    .list(self.blocks.len())
                    .w(cpui::Sizing::FILL)
                    .h(90)
                    .estimated_row_height(34)
                    .row_key(|i| i)
                    .show(|ui, i| {
                        crate::paint_block(
                            ui,
                            &self.blocks[i],
                            &mut self.math,
                            &mut self.images,
                            "",
                        );
                    });
                if let Some(top) = self.top.take() {
                    ui.set_top_row(&list, top, 0.);
                }
            } else {
                for (index, block) in self.blocks.iter().take(self.paint_rows).enumerate() {
                    ui.key(index, |ui| {
                        crate::paint_block(ui, block, &mut self.math, &mut self.images, "")
                    });
                }
            }
        });
    }
}
fn bounds(d: &Driver<Page>, text: &str) -> cpui::accesskit::Rect {
    d.nodes()
        .into_iter()
        .find(|(_, node)| node.role() == Role::Label && node.value() == Some(text))
        .unwrap_or_else(|| panic!("Missing table cell {text}"))
        .1
        .bounds()
        .unwrap()
}
#[test]
fn one_header_action_copies_body_rows_not_present_in_the_view() {
    let mut d = Driver::with_size(
        Page {
            blocks: crate::document::markdown(
                "| First | Second |\n| --- | --- |\n| One | Two |\n| Hidden | 尾 |\n",
            ),
            math: Math::default(),
            images: inline_images::Images::default(),
            paint_rows: 2,
            virtualized: false,
            top: None,
        },
        480.,
        180.,
    );
    d.frame();
    let header = bounds(&d, "First");
    d.ctx.input.pointer = Some((32., ((header.y0 + header.y1) / 2.) as f32));
    d.frame();
    let label = assets::t("raw.copyAll");
    let copies = d
        .nodes()
        .into_iter()
        .filter(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
        .collect::<Vec<_>>();
    assert_eq!(copies.len(), 1);
    let button = copies[0].1.bounds().unwrap();
    let clicked = d.click_at((
        ((button.x0 + button.x1) * 0.5) as f32,
        ((button.y0 + button.y1) * 0.5) as f32,
    ));
    assert_eq!(
        clicked.clipboard.or_else(|| d.frame().clipboard).as_deref(),
        Some("First\tSecond\nOne\tTwo\nHidden\t尾")
    );
}

#[test]
fn columns_measure_visible_file_labels_line_numbers_and_code_padding() {
    let mut d = Driver::with_size(
        Page {
            blocks: crate::document::markdown(
                "| A | B | C | D | E | F | G |\n| --- | --- | --- | --- | --- | --- | --- |\n\
                 | [a/very/long/path/source.rs](source.rs) | [source.rs](source.rs) \
                 | [source.rs](source.rs#L12345-L23456) \
                 | `long_identifier_name` | [`long_identifier_name`](source.rs) \
                 | [Dockerfile:24-27](Dockerfile#L24-L27) | [Dockerfile](Dockerfile#L24-L27) |\n",
            ),
            math: Math::default(),
            images: inline_images::Images::default(),
            paint_rows: 1,
            virtualized: false,
            top: None,
        },
        1000.,
        100.,
    );
    let table = layout(&d.app.blocks[0]).unwrap();
    for _ in 0..12 {
        d.frame();
        let state = table.table.state.lock().unwrap();
        let measured = state.measured.as_ref().unwrap();
        if measured.next_row == 2 {
            let widths = &measured.widths;
            assert_eq!(widths[0], widths[1]);
            assert!(widths[2] > widths[1]);
            assert_eq!(widths[3] - widths[4], 8.);
            assert_eq!(widths[5], widths[6]);
            return;
        }
    }
    panic!("The table did not finish measuring");
}

#[test]
fn horizontal_input_survives_replacing_and_committing_a_streaming_row() {
    let header = "| First | Second |\n| --- | --- |\n";
    let mut blocks = crate::document::markdown(header);
    let table = layout(&blocks[0]).unwrap();
    blocks.push(crate::document::unfinished_row(header, "| Body").unwrap());
    provisional(&table, &mut blocks[1..]);
    let mut d = Driver::with_size(
        Page {
            blocks,
            math: Math::default(),
            images: inline_images::Images::default(),
            paint_rows: 2,
            virtualized: false,
            top: None,
        },
        150.,
        180.,
    );
    let body = bounds(&d, "Body");
    d.ctx.input.pointer = Some((40., ((body.y0 + body.y1) / 2.) as f32));
    for (line, expected) in [("| Body | X", 20.), ("| Body | XY |", 40.)] {
        d.ctx.input.scroll_x = 20.;
        d.app.blocks[1] = crate::document::unfinished_row(header, line).unwrap();
        if line.ends_with('|') {
            append(&table, &mut d.app.blocks[1..]);
        } else {
            provisional(&table, &mut d.app.blocks[1..]);
        }
        d.frame();
        d.frame();
        let offset = f32::from_bits(table.table.offset.load(Ordering::Relaxed));
        assert!((offset - expected).abs() < 0.1, "{line}: {offset}");
        assert!((bounds(&d, "First").x0 - bounds(&d, "Body").x0).abs() < 0.5);
    }
    // The same widget positions can be reused after a conversation switch.
    d.ctx.input.scroll_x = -10.;
    d.app.blocks = crate::document::markdown("| New | Table |\n| --- | --- |\n| Other | Row |\n");
    d.frame();
    d.frame();
    assert!((bounds(&d, "Other").x0 - body.x0).abs() < 0.5);
}

#[test]
fn table_rows_keep_shared_columns_and_horizontal_scroll_across_font_changes_without_unbounded_first_frame_measurement()
 {
    for (width, dpi, zoom, dark) in [
        (900., 1., 1., false),
        (300., 1.25, 1., false),
        (600., 1.25, 1.5, true),
    ] {
        let blocks = crate::document::markdown(
            "| First | Second | Third | Fourth |\n| :--- | :---: | ---: | --- |\n| A longer first cell | Body two | Body three | Body four |\n| Tail first | Tail two | Tail three | Tail four |\n",
        );
        let fonts = assets::fonts(&serde_json::json!({}));
        let mut d = Driver {
            r: Offscreen::with_fonts(width, 600., dpi, &fonts).unwrap(),
            ctx: Context::new(Theme {
                motion: 0.,
                ..if dark { Theme::dark() } else { Theme::light() }
            }),
            app: Page {
                blocks,
                math: Math::default(),
                images: inline_images::Images::default(),
                paint_rows: usize::MAX,
                virtualized: false,
                top: None,
            },
        };
        d.ctx.set_zoom(zoom);
        measure_visible_rows(&mut d);
        check_scaled_columns(d, width, zoom, dpi);
    }
    let mut source = String::from("| Name | Count |\n| --- | --- |\n");
    for index in 0..512 {
        source.push_str(&format!("| Row {index} | {index} |\n"));
    }
    let d = Driver::with_size(
        Page {
            blocks: crate::document::markdown(&source),
            math: Math::default(),
            images: inline_images::Images::default(),
            paint_rows: 3,
            virtualized: true,
            top: None,
        },
        150.,
        400.,
    );
    verify_wheel_offset(d)
}

fn verify_wheel_offset(mut d: crate::test_driver::Driver<crate::document_table::view_tests::Page>) {
    let table = layout(&d.app.blocks[0]).unwrap();
    let unscrolled = bounds(&d, "Name");
    {
        let state = table.table.state.lock().unwrap();
        let measured = state.measured.as_ref().unwrap();
        assert_eq!((measured.next_row, measured.next_column), (0, 0));
    }
    // Widen the logical viewport without replacing the font system or table.
    d.ctx.set_zoom(0.5);
    d.frame();
    {
        let state = table.table.state.lock().unwrap();
        let measured = state.measured.as_ref().unwrap();
        assert!((1..=128).contains(&(measured.next_row * 2 + measured.next_column)));
    }
    for _ in 0..2048 {
        d.frame();
        let state = table.table.state.lock().unwrap();
        if state.measured.as_ref().unwrap().next_row == state.rows.len() {
            break;
        }
    }
    {
        let state = table.table.state.lock().unwrap();
        let measured = state.measured.as_ref().unwrap();
        assert_eq!(
            (measured.next_row, measured.next_column),
            (state.rows.len(), 0)
        );
        table.table.offset.store(30f32.to_bits(), Ordering::Relaxed);
    }
    d.ctx.set_zoom(1.);
    for _ in 0..3 {
        d.frame();
    }
    let initial = bounds(&d, "Name");
    assert!(
        (unscrolled.x0 - initial.x0 - 30.).abs() < 0.5,
        "The restored offset must apply before leaving the viewport"
    );
    d.app.top = Some(100);
    for _ in 0..3 {
        d.frame();
    }
    assert!(
        !d.nodes()
            .iter()
            .any(|(_, node)| node.value() == Some("Name")),
        "Header must actually leave the virtual list"
    );
    d.app.top = Some(0);
    for _ in 0..4 {
        d.frame();
    }
    let restored = bounds(&d, "Name");
    assert!(
        (initial.x0 - restored.x0).abs() < 0.5,
        "Virtual re-entry reset the table offset: {initial:?}, {restored:?}"
    );
    assert!((f32::from_bits(table.table.offset.load(Ordering::Relaxed)) - 30.).abs() < 0.1);
}

fn check_scaled_columns(
    mut d: crate::test_driver::Driver<crate::document_table::view_tests::Page>,
    width: f32,
    zoom: f32,
    dpi: f32,
) {
    let before = bounds(&d, "First");
    if width / zoom < 4. * (6. * 14. * 0.9 + 24.) {
        let body = bounds(&d, "A longer first cell");
        d.ctx.input.pointer = Some((40., ((body.y0 + body.y1) / 2.) as f32));
        d.ctx.input.scroll_x = 180.;
        for _ in 0..5 {
            d.frame();
        }
        let after = bounds(&d, "First");
        assert!(
            after.x0 < before.x0 - 20.,
            "Horizontal input did not scroll the table: {before:?}, {after:?}"
        );
        assert!((after.x0 - bounds(&d, "A longer first cell").x0).abs() < 0.5);
        // Once all columns fit, no row may retain the old horizontal displacement.
        d.r = Offscreen::new(1000., 600., dpi).unwrap();
        for _ in 0..3 {
            d.frame();
        }
        let left = bounds(&d, "First").x0;
        assert!((left - before.x0).abs() < 0.5, "header at {left}");
        assert!((left - bounds(&d, "A longer first cell").x0).abs() < 0.5);
    }
    let initial = layout(&d.app.blocks[0]).unwrap();
    let revision = initial
        .table
        .state
        .lock()
        .unwrap()
        .measured
        .as_ref()
        .unwrap()
        .key
        .2;
    d.r = Offscreen::with_fonts(
        width,
        600.,
        dpi,
        &assets::fonts(&serde_json::json!({"fontSans":"Arial"})),
    )
    .unwrap();
    for _ in 0..3 {
        d.frame();
    }
    assert_ne!(
        revision,
        initial
            .table
            .state
            .lock()
            .unwrap()
            .measured
            .as_ref()
            .unwrap()
            .key
            .2
    );
}

fn measure_visible_rows(
    d: &mut crate::test_driver::Driver<crate::document_table::view_tests::Page>,
) {
    for _ in 0..5 {
        d.frame();
    }
    for column in [
        ["First", "A longer first cell", "Tail first"],
        ["Second", "Body two", "Tail two"],
        ["Third", "Body three", "Tail three"],
        ["Fourth", "Body four", "Tail four"],
    ] {
        let header = bounds(d, column[0]);
        for text in &column[1..] {
            let body = bounds(d, text);
            assert!(
                (header.x0 - body.x0).abs() < 0.5 && (header.x1 - body.x1).abs() < 0.5,
                "Columns drift: {header:?}, {body:?}"
            );
        }
        assert!(header.x1 - header.x0 >= 6. * 14. * 0.9 - 1.);
    }
}
