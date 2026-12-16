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
    assert!(
        table
            .table
            .state
            .lock()
            .unwrap()
            .measured
            .as_ref()
            .unwrap()
            .next
            <= 128
    );
    for _ in 0..2048 {
        d.frame();
        let state = table.table.state.lock().unwrap();
        if state.measured.as_ref().unwrap().next == state.cells.len() {
            break;
        }
    }
    {
        let state = table.table.state.lock().unwrap();
        assert_eq!(state.measured.as_ref().unwrap().next, state.cells.len());
        table.table.offset.store(30f32.to_bits(), Ordering::Relaxed);
    }
    for _ in 0..3 {
        d.frame();
    }
    let initial = bounds(&d, "Name");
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
