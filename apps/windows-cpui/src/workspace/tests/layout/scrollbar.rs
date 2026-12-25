use super::*;

struct Page(Conversation, bool, &'static str);
impl cpui::App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        assets::set_current(&self.0.product.prefs, self.1);
        let mut theme = assets::theme(&self.0.product.prefs, self.1);
        theme.motion = 0.;
        ui.with_theme(theme, |ui| {
            ui.column()
                .fill()
                .gap(0)
                .bg(theme.background)
                .children(|ui| match self.2 {
                    "diff" => self.0.diff_ui(ui),
                    _ => self.0.source_ui(ui),
                });
        });
    }
}
const W: f32 = 700.;
const H: f32 = 600.;
fn fixture(view: &str, wrap: bool) -> Conversation {
    // Line 140 is far wider than the view, so that without wrapping the content scrolls
    // across; it stays out of view until scrolled to.
    let line = |n: usize| {
        if n == 140 {
            "x".repeat(400)
        } else {
            format!("line {n}")
        }
    };
    let mut app = Conversation::default();
    app.product.prefs["themeId"] = json!("default");
    if !wrap {
        app.product.prefs["codeWrap"] = json!(false);
    }
    if view == "diff" {
        let rows = (1..=150)
            .map(|n| json!({"kind":"context","oldLine":n,"newLine":n,"text":line(n)}))
            .collect::<Vec<_>>();
        app.workspace.set_review(json!({ "rows": rows }));
    } else {
        let (path, language) = match view {
            "markdown" => ("notes.md", Some("markdown".to_owned())),
            _ => ("notes.txt", None),
        };
        let separator = if view == "markdown" { "\n\n" } else { "\n" };
        let text = (1..=150).map(line).collect::<Vec<_>>().join(separator);
        app.read_file(path.into());
        app.receive_reply(
            app.product.next,
            file(
                path,
                FilePreviewContent::Text {
                    text,
                    language,
                    truncated: false,
                },
            ),
        );
    }
    app
}
fn near(pixel: u32, color: cpui::Color) -> bool {
    let channels = [(pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255];
    channels
        .iter()
        .zip([color.r, color.g, color.b])
        .all(|(&have, want)| (have as f32 - want * 255.).abs() <= 3.)
}
fn snapshot(d: &crate::test_driver::Driver<Page>, view: &str, wrap: bool, dark: bool) {
    if let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") {
        let image = d.r.snapshot();
        let mode = if wrap { "wrap" } else { "nowrap" };
        let theme = if dark { "dark" } else { "light" };
        let name = format!("scrollbar-{view}-{mode}-{theme}.png");
        let path = std::path::Path::new(&directory).join(name);
        let mut encoder = png::Encoder::new(
            std::fs::File::create(path).unwrap(),
            image.width,
            image.height,
        );
        encoder.set_color(png::ColorType::Rgba);
        let pixels = image
            .pixels
            .iter()
            .flat_map(|v| [(v >> 16) as u8, (v >> 8) as u8, *v as u8, (v >> 24) as u8])
            .collect::<Vec<_>>();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&pixels).unwrap();
    }
}
type Thumb = (usize, usize, u32);
fn drag(d: &mut crate::test_driver::Driver<Page>, x: usize, thumb: Option<Thumb>) -> bool {
    let shown = |d: &crate::test_driver::Driver<Page>, text: &str| {
        d.nodes()
            .iter()
            .any(|(_, node)| node.label() == Some(text) || node.value() == Some(text))
    };
    let before = shown(d, "line 1");
    let mut dragged = false;
    if let Some((start, end, _)) = thumb {
        let middle = (start + end) as f32 / 2.;
        d.ctx.input.pointer = Some((x as f32, middle));
        d.frame();
        (d.ctx.input.pressed, d.ctx.input.down) = (true, true);
        d.frame();
        d.ctx.input.pressed = false;
        for step in 1..=3 {
            d.ctx.input.pointer = Some((x as f32, middle + 50. * step as f32));
            d.frame();
        }
        (d.ctx.input.released, d.ctx.input.down) = (true, false);
        d.frame();
        d.ctx.input.released = false;
        d.frame();
        dragged = before && !shown(d, "line 1");
    }
    dragged
}
pub(super) fn check(view: &'static str, wrap: bool, dark: bool) -> (bool, String) {
    // The middle of Web's 10 px `.file-preview-scrollbar` at the right edge.
    let x = W as usize - 7;
    let app = fixture(view, wrap);
    let mut d = crate::test_driver::Driver::with_size(Page(app, dark, view), W, H);
    d.frame();
    let background = assets::theme(&d.app.0.product.prefs, dark).background;
    let palette = assets::current_palette();
    let thumb = assets::color(&palette["scrollbarThumb"]);
    let expected = background.mix(cpui::Color { a: 1., ..thumb }, thumb.a);
    // The first run of painted pixels down the bar's column, and its middle pixel.
    let find = |d: &crate::test_driver::Driver<Page>| {
        let image = d.r.snapshot();
        let at = |y: usize| image.pixels[y * image.width as usize + x];
        let start = (0..image.height as usize).find(|&y| !near(at(y), background))?;
        let end = (start..image.height as usize)
            .find(|&y| near(at(y), background))
            .unwrap_or(image.height as usize);
        Some((start, end, at((start + end) / 2)))
    };
    let away = find(&d);
    snapshot(&d, view, wrap, dark);
    d.ctx.input.pointer = Some((W / 2., H / 2.));
    d.frame();
    d.frame();
    let over = find(&d);
    let dragged = drag(&mut d, x, away.or(over));
    let colored = away.is_some_and(|(_, _, pixel)| near(pixel, expected));
    let ok =
        away.is_some_and(|(start, end, _)| start < 10 && end - start >= 24) && colored && dragged;
    (
        ok,
        format!(
            "{view} wrap={wrap} dark={dark}: pointer away {away:?}, pointer over \
                         {over:?}, thumb color {colored}, drag scrolls {dragged}"
        ),
    )
}
