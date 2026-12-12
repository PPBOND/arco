use cpui::{App, Bitmap, Context, Key, Offscreen, Rect, Theme, Ui};

struct Page {
    first: bool,
    range: Option<cpui::SelectionRange>,
    image: Bitmap,
    rect: Rect,
}
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().w(360).p(20).gap(20).children(|ui| {
            if self.first {
                ui.selection_block("document", [10, 0, 0], |ui| {
                    ui.text("中文 alpha").line_height(20).w_fill().selectable();
                });
            }
            ui.selection_block("document", [20, 0, 0], |ui| {
                ui.rich_text::<()>(|text| {
                    text.bold("second ");
                    text.code("block");
                })
                .line_height(20)
                .w_fill()
                .selectable();
            });
            self.rect = ui
                .rich_text::<()>(|text| {
                    text.text("before ");
                    text.inline_image("formula", &self.image, 20., 30., 24.);
                    text.text(" after");
                })
                .line_height(24)
                .w(100)
                .selectable()
                .response()
                .rect();
        });
        if let Some(range) = ui.take_selection_copy("document") {
            self.range = Some(range);
            ui.copy_text("中文 alpha\nsecond block");
        }
    }
}
fn bitmap(r: u8, g: u8) -> Bitmap {
    Bitmap::from_rgba(2, 2, [r, g, 0, 255].repeat(4)).unwrap()
}
fn page() -> (Context, Offscreen, Page) {
    let mut ctx = Context::new(Theme::light());
    let mut target = Offscreen::new(400., 300., 1.).unwrap();
    let mut app = Page {
        first: true,
        range: None,
        image: bitmap(255, 0),
        rect: Rect::new(0., 0., 0., 0.),
    };
    ctx.frame(&mut target, &mut app);
    (ctx, target, app)
}
#[test]
fn cross_block_copy_keeps_an_offscreen_anchor_and_cjk_offsets() {
    let (mut ctx, mut target, mut app) = page();
    ctx.input.pointer = Some((20., 28.));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut target, &mut app);
    ctx.input.pointer = Some((370., 68.));
    ctx.frame(&mut target, &mut app);
    ctx.input.released = true;
    ctx.input.down = false;
    ctx.frame(&mut target, &mut app);
    app.first = false;
    ctx.frame(&mut target, &mut app);
    ctx.input.keys.push(Key::Copy);
    let first = ctx.frame(&mut target, &mut app);
    let output = ctx.frame(&mut target, &mut app);
    let range = app.range.expect("document copy request");
    assert_eq!(range.start.order, [10, 0, 0]);
    assert_eq!(range.start.byte, 0);
    assert_eq!(range.end.order, [20, 0, 0]);
    assert_eq!(range.end.byte, "second block".len());
    assert_eq!(
        first.clipboard.or(output.clipboard).as_deref(),
        Some("中文 alpha\nsecond block")
    );
}
#[test]
fn inline_images_wrap_as_one_run_and_invalidate_changed_pixels() {
    let (mut ctx, mut target, mut app) = page();
    ctx.frame(&mut target, &mut app);
    assert!(app.rect.h >= 30., "inline paragraph bounds: {:?}", app.rect);
    let red = target
        .snapshot()
        .pixels
        .iter()
        .filter(|&&px| px & 0xffffff == 0xff0000)
        .count();
    assert!(red >= 400, "inline raster should be drawn: {red}");
    app.image = bitmap(0, 255);
    ctx.frame(&mut target, &mut app);
    let snapshot = target.snapshot();
    assert_eq!(
        snapshot
            .pixels
            .iter()
            .filter(|&&px| px & 0xffffff == 0xff0000)
            .count(),
        0
    );
    assert!(
        snapshot
            .pixels
            .iter()
            .filter(|&&px| px & 0xffffff == 0x00ff00)
            .count()
            >= 400
    );
}
