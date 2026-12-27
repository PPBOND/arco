use super::*;
use crate::Conversation;
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::accesskit::{Node, Role};
use cpui::{App, Context, Key, Offscreen, Theme};

/// The conversation fixture, which opens `open` in the viewer on its first frame.
struct Page {
    app: Conversation,
    open: Option<Rc<RefCell<Picture>>>,
}

impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if let Some(picture) = self.open.take() {
            let all = slides(&self.app.timeline, "codex:fixture", "C:/fixture/workspace");
            self.app.viewer.open_among(ui, picture.into(), all);
        }
        self.app.render(ui);
    }
}

struct Run {
    context: Context,
    target: Offscreen,
    page: Page,
}

impl Run {
    fn frame(&mut self) {
        self.context.frame(&mut self.target, &mut self.page);
    }

    fn frames(&mut self, count: usize) {
        for _ in 0..count {
            self.frame();
        }
    }

    fn nodes(&self) -> Vec<Node> {
        let tree = self.context.accessibility();
        tree.nodes.into_iter().map(|(_, node)| node).collect()
    }

    fn find(&self, role: Role, label: &str) -> Option<Node> {
        (self.nodes().into_iter()).rfind(|node| node.role() == role && node.label() == Some(label))
    }

    /// The viewer's image: the last button so named, as the dialog is declared over the
    /// timeline, whose images are named "preview image".
    fn image(&self) -> Bounds {
        bounds(
            &self
                .find(Role::Button, assets::t("item.image"))
                .expect("viewer image"),
        )
    }

    fn dialog(&self) -> Option<Bounds> {
        self.find(Role::Dialog, assets::t("item.image"))
            .map(|node| bounds(&node))
    }

    fn press(&mut self, at: (f32, f32)) {
        let input = &mut self.context.input;
        (input.pointer, input.pressed, input.down) = (Some(at), true, true);
        self.frame();
    }

    fn release(&mut self) {
        let input = &mut self.context.input;
        (input.released, input.down) = (true, false);
        self.frame();
    }

    fn click_at(&mut self, at: (f32, f32)) {
        self.press(at);
        self.release();
        self.frames(2);
    }

    fn click(&mut self, label: &str) {
        let node = self.find(Role::Button, label).expect(label);
        self.click_at(bounds(&node).center());
    }

    fn shortcut(&mut self, shortcut: Shortcut) {
        self.context.input.shortcuts.push(shortcut);
        self.frames(2);
    }

    fn zoom(&self) -> Option<f32> {
        self.page.app.viewer.zoom
    }
}

#[derive(Clone, Copy, Debug)]
struct Bounds {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

impl Bounds {
    fn size(self) -> (f32, f32) {
        (self.x1 - self.x0, self.y1 - self.y0)
    }

    fn center(self) -> (f32, f32) {
        ((self.x0 + self.x1) / 2., (self.y0 + self.y1) / 2.)
    }
}

fn bounds(node: &Node) -> Bounds {
    let b = node.bounds().expect("bounds");
    Bounds {
        x0: b.x0 as f32,
        y0: b.y0 as f32,
        x1: b.x1 as f32,
        y1: b.y1 as f32,
    }
}

fn still(width: u32, height: u32) -> Rc<RefCell<Picture>> {
    let pixels = vec![160; width as usize * height as usize * 4];
    let bitmap = Bitmap::from_rgba(width, height, pixels).unwrap();
    Rc::new(RefCell::new(Picture::Still(bitmap)))
}

/// The 128 × 128 icon as a conversation carries it, decoded by the image worker.
fn encoded() -> Rc<RefCell<Picture>> {
    let png = include_bytes!("../../desktop/icons/128x128.png");
    Rc::new(RefCell::new(Picture::Encoded {
        mime: "image/png".into(),
        data: STANDARD.encode(png),
    }))
}

/// Opens `picture` in the fixture conversation in a `width` × `height` window, and renders
/// until it is decoded and shown.
fn open(picture: Rc<RefCell<Picture>>, (width, height): (f32, f32), dark: bool) -> Run {
    let mut app = crate::render_tests::conversation_fixture();
    if dark {
        app.product.prefs["theme"] = serde_json::json!("dark");
    }
    let fonts = assets::fonts(&app.product.prefs);
    let mut run = Run {
        context: Context::new(Theme::light()),
        target: Offscreen::with_fonts(width, height, 1., &fonts).unwrap(),
        page: Page {
            app,
            open: Some(picture.clone()),
        },
    };
    // One decode thread serves every test in the process, so under a parallel run the picture
    // can arrive a few frames late.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        run.frame();
        let decoded = !picture.borrow().loading();
        let shown = run.find(Role::Button, assets::t("item.image")).is_some();
        if (decoded && shown) || Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    run.frames(2);
    run
}

#[test]
fn a_large_image_fits_the_window() {
    for (window, dark) in [
        ((1152., 720.), false),
        ((1152., 720.), true),
        ((640., 480.), false),
    ] {
        let run = open(still(3000, 2000), window, dark);
        let image = run.image();
        let dialog = run.dialog().expect("dialog");
        let scale = run.context.zoom();
        let (width, height) = (window.0 / scale, window.1 / scale);
        for edge in [image, dialog] {
            assert!(
                edge.x0 >= MARGIN - 0.5
                    && edge.y0 >= MARGIN - 0.5
                    && edge.x1 <= width - MARGIN + 0.5
                    && edge.y1 <= height - MARGIN + 0.5,
                "{window:?}: {edge:?}"
            );
        }
        let (w, h) = image.size();
        assert!((w / h - 1.5).abs() < 0.01, "{window:?}: {image:?}");
        // Fitted: as large as the window's height allows.
        assert!(
            h >= largest_view((width, height)).1 - 1.,
            "{window:?}: {image:?}"
        );
        // The controls below a narrow picture can be wider than it.
        assert!(
            dialog.size().0 <= w.max(MIN_VIEW.0) + 2. * PAD + 1.,
            "{dialog:?} {image:?}"
        );
        assert_eq!(run.zoom(), None);
        assert!(
            run.find(Role::Button, "100%").is_some(),
            "the toggle offers full size"
        );
    }
}

#[test]
fn fitted_picture_reuses_the_sample_and_copies_the_source() {
    let bitmap = std::env::var_os("ARCO_TEST_ORIGINAL_PNG")
        .map(|path| Bitmap::from_png(&std::fs::read(path).unwrap()).unwrap())
        .unwrap_or_else(|| Bitmap::from_rgba(960, 640, vec![255; 960 * 640 * 4]).unwrap());
    let mut run = open(
        Rc::new(RefCell::new(Picture::Still(bitmap.clone()))),
        (800., 560.),
        false,
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    // A full queue turns the first request away, and the viewer asks again a little later.
    while run.page.app.viewer.scaled.pending() || run.page.app.viewer.scaled.bytes() == 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
        run.frame();
    }
    let cached = run.page.app.viewer.scaled.bytes();
    assert!(cached > 0 && cached < bitmap.rgba().len());
    run.frames(3);
    assert_eq!(run.page.app.viewer.scaled.bytes(), cached);
    assert!(!run.page.app.viewer.scaled.pending());
    run.context.input.shortcuts.push(Shortcut::command('c'));
    let output = run.context.frame(&mut run.target, &mut run.page);
    let image = output.clipboard_image.unwrap();
    assert_eq!(image.size(), bitmap.size());
    assert_eq!(Bitmap::from_png(image.png()).unwrap().rgba(), bitmap.rgba());
    run.click("100%");
    assert_eq!(run.page.app.viewer.scaled.bytes(), 0);
    crate::render_tests::save(&run.target, "original-pixels");
}

#[test]
fn actual_size_preserves_alternating_single_pixel_lines() {
    let mut pixels = Vec::new();
    for i in 0..256 * 128 {
        let value = if i % 2 == 0 { 0 } else { 255 };
        pixels.extend([value, value, value, 255]);
    }
    let picture = Rc::new(RefCell::new(Picture::Still(
        Bitmap::from_rgba(256, 128, pixels).unwrap(),
    )));
    let mut run = open(picture, (900., 610.), false);
    run.context.input.time = Some(Instant::now() + Duration::from_secs(1));
    run.frame();
    crate::render_tests::save(&run.target, "pixel-lines");
    let snap = run.target.snapshot();
    let at = (snap.height / 2 * snap.width + snap.width / 2) as usize;
    let row = &snap.pixels[at - 105..at + 105];
    assert!(
        row.windows(2)
            .all(|pair| (pair[0] & 255).abs_diff(pair[1] & 255) == 255),
        "{:?} {:x?}",
        run.image(),
        &row[..16]
    );
}

#[test]
fn control_c_copies_original_pixels_at_any_zoom() {
    let mut run = open(still(800, 600), (640., 480.), false);
    // An earlier copy is still waiting for a connection.
    run.page.app.product.connected = false;
    run.page.app.viewer.copying = Some(Copying::Whole(Reading::new(embedded())));
    run.context.input.shortcuts.push(Shortcut::command('c'));
    run.context.input.keys.push(Key::Copy);
    let output = run.context.frame(&mut run.target, &mut run.page);
    let image = output
        .clipboard_image
        .expect("Ctrl+C should copy the image");
    assert_eq!(image.size(), (800, 600));
    assert!(run.page.app.viewer.copying.is_none());
    assert_eq!(
        &Bitmap::from_png(image.png()).unwrap().rgba()[..4],
        &[160, 160, 160, 160]
    );
}

fn embedded() -> crate::inline_images::Key {
    crate::inline_images::Key {
        cwd: String::new(),
        source: crate::inline_images::Source::Embedded {
            thread: "fixture".into(),
            ordinal: 2,
            index: 0,
        },
        size: crate::inline_images::Size::Whole,
    }
}

#[test]
fn a_failed_or_reduced_original_never_copies_the_preview() {
    let mut run = open(still(32, 32), (800., 600.), false);
    for picture in [Rc::new(RefCell::new(Picture::Invalid)), still(128, 128)] {
        run.page.app.viewer.whole = Some(Reading {
            key: embedded(),
            picture: Some(picture),
            full_size: Some((512, 512)),
        });
        run.frames(2);
        assert!(run.page.app.viewer.failed);
        assert!(
            run.find(Role::Button, assets::t("common.copy"))
                .unwrap()
                .is_disabled()
        );
        run.context.input.shortcuts.push(Shortcut::command('c'));
        let output = run.context.frame(&mut run.target, &mut run.page);
        assert!(output.clipboard_image.is_none());
    }
}

#[test]
fn navigation_reuses_an_original_returned_for_an_attachment() {
    use crate::inline_images::{Preview, Size};
    let mut images = Images::default();
    images.begin(true, true, 1.);
    let mut key = embedded();
    key.size = Size::Attachment;
    images.look(&key);
    assert_eq!(images.requests(), [key.clone()]);
    images.finish(
        key.clone(),
        Some(arco_proto::rpc::FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: STANDARD.encode(include_bytes!("../../desktop/icons/128x128.png")),
            full_size: None,
        }),
    );
    let Preview::Picture(original) = images.look(&key) else {
        panic!("missing attachment");
    };
    let mut viewer = Viewer {
        slides: vec![Slide::Shown(still(1, 1)), Slide::Read(embedded())],
        ..Viewer::default()
    };
    viewer.go(1, &images);
    assert!(viewer.shows_whole());
    assert!(Rc::ptr_eq(viewer.picture.as_ref().unwrap(), &original));
}

#[test]
fn small_images_are_never_blown_up_and_sit_centered() {
    for (picture, side) in [(encoded(), 128.), (still(16, 16), 16.)] {
        let mut run = open(picture, (1152., 720.), false);
        let image = run.image();
        let (w, h) = image.size();
        assert!(
            (w * run.context.zoom() - side).abs() < 0.5
                && (h * run.context.zoom() - side).abs() < 0.5,
            "{image:?}"
        );
        let dialog = run.dialog().expect("dialog");
        assert!(dialog.size().0 >= MIN_VIEW.0 + 2. * PAD - 0.5, "{dialog:?}");
        assert!(
            (image.center().0 - dialog.center().0).abs() < 1.,
            "{image:?} {dialog:?}"
        );
        let toggle = run.find(Role::Button, "100%").expect("toggle");
        assert!(toggle.is_disabled(), "it already shows at 100%");
        // A click on the scrim closes it.
        run.click_at((8., 360.));
        assert!(run.dialog().is_none());
        assert!(run.page.app.viewer.picture.is_none());
    }
}

#[test]
fn full_size_scrolls_and_pans_and_a_drag_is_not_a_click() {
    let mut run = open(still(3000, 2000), (1152., 720.), false);
    let fitted = run.image();
    run.click_at(fitted.center());
    assert_eq!(run.zoom(), Some(1.));
    let full = run.image();
    assert!(
        (full.size().0 * run.context.zoom() - 3000.).abs() < 0.5
            && (full.size().1 * run.context.zoom() - 2000.).abs() < 0.5,
        "{full:?}"
    );
    let dialog = run.dialog().expect("dialog");
    assert!(full.size().0 > dialog.size().0 && full.size().1 > dialog.size().1);
    // The point clicked, the middle, stays under the pointer.
    let (x, y) = (
        full.center().0 - fitted.center().0,
        full.center().1 - fitted.center().1,
    );
    assert!(x.abs() < 2. && y.abs() < 2., "{fitted:?} {full:?}");

    run.context.input.pointer = Some(dialog.center());
    run.context.input.scroll = 300.;
    run.frames(2);
    let scrolled = run.image();
    assert!(scrolled.y0 < full.y0 - 100., "{full:?} {scrolled:?}");

    let from = dialog.center();
    run.press(from);
    run.frame();
    for step in 1..=4 {
        let step = step as f32;
        run.context.input.pointer = Some((from.0 + 30. * step, from.1 + 20. * step));
        run.frame();
    }
    run.release();
    run.frames(2);
    assert_eq!(run.zoom(), Some(1.), "the drag pans rather than toggles");
    let panned = run.image();
    assert!(
        (panned.x0 - scrolled.x0 - 120.).abs() < 2. && (panned.y0 - scrolled.y0 - 80.).abs() < 2.,
        "{scrolled:?} {panned:?}"
    );

    run.click_at(panned.center());
    assert_eq!(run.zoom(), None, "a click fits it again");
}

#[test]
fn the_toolbar_names_its_controls_and_the_keyboard_zooms() {
    let mut run = open(still(3000, 2000), (1152., 720.), false);
    for label in [
        assets::t("native.zoomOut"),
        assets::t("native.zoomIn"),
        "100%",
        assets::t("common.copy"),
        assets::t("common.close"),
    ] {
        assert!(run.find(Role::Button, label).is_some(), "{label}");
    }
    let size = "3000 × 2000";
    assert!(
        run.nodes()
            .iter()
            .any(|node| node.label() == Some(size) || node.value() == Some(size))
    );
    run.shortcut(Shortcut::new('='));
    assert_eq!(run.zoom(), Some(0.33));
    run.click(assets::t("native.zoomIn"));
    assert_eq!(run.zoom(), Some(0.5));
    run.shortcut(Shortcut::new('-'));
    assert_eq!(run.zoom(), Some(0.33));
    run.shortcut(Shortcut::new('0'));
    assert_eq!(run.zoom(), None);
    run.click(assets::t("common.close"));
    assert!(run.dialog().is_none());
    assert!(run.page.app.viewer.picture.is_none());
}

#[test]
fn escape_closes_and_the_next_picture_opens_fitted() {
    let mut run = open(still(3000, 2000), (1152., 720.), false);
    let fitted = run.image();
    run.click_at(fitted.center());
    assert_eq!(run.zoom(), Some(1.));
    run.context.input.keys.push(Key::Escape);
    run.frames(2);
    assert!(run.dialog().is_none());
    let viewer = &run.page.app.viewer;
    assert!(viewer.picture.is_none() && viewer.zoom.is_none() && viewer.scroll.is_none());
    run.page.open = Some(still(2000, 3000));
    run.frames(3);
    assert_eq!(run.zoom(), None);
    let (w, h) = run.image().size();
    assert!((h / w - 1.5).abs() < 0.01, "{w} × {h}");
}

#[test]
fn zoom_steps_stop_at_the_ends_and_anchor_the_point_under_the_pointer() {
    assert_eq!(step(0.302, 0.302, true), 0.33);
    assert_eq!(step(0.302, 0.302, false), 0.25);
    assert_eq!(step(0.25, 0.302, false), 0.25);
    assert_eq!(step(0.13, 0.13, false), 0.13);
    assert_eq!(step(4., 1., true), 6.);
    assert_eq!(step(8., 1., true), 8.);
    let small = measure((1152., 720.), (16, 16), None, 1.);
    assert_eq!(
        (small.fit, small.image, small.view),
        (1., (16., 16.), MIN_VIEW)
    );
    let before = measure((1152., 720.), (3000, 2000), None, 1.);
    let after = measure((1152., 720.), (3000, 2000), Some(1.), 1.);
    let middle = (before.view.0 / 2., before.view.1 / 2.);
    let (x, y) = anchored(before, after, (0., 0.), middle);
    assert!((x + after.view.0 / 2. - 1500.).abs() < 1., "{x}");
    assert!((y + after.view.1 / 2. - 1000.).abs() < 1., "{y}");
    let corner = anchored(before, after, (0., 0.), (0., 0.));
    assert_eq!(corner, (0., 0.));
    let at = (middle.0 - 100., middle.1);
    let (x, _) = anchored(before, after, (0., 0.), at);
    let point = at.0 / before.image.0 * after.image.0;
    assert!((point - x - after.view.0 / 2. + 100.).abs() < 0.01);
}

#[test]
fn actual_size_matches_source_pixels_across_display_and_app_scales() {
    for scale in [0.8, 1., 1.10, 1.25 * 1.10, 1.5 * 1.10, 2.] {
        let size = (1536, 1024);
        let window = (1024., 690.);
        let actual = measure(window, size, Some(1.), scale);
        assert_eq!((actual.image.0 * scale).round(), size.0 as f32);
        assert_eq!((actual.image.1 * scale).round(), size.1 as f32);
        let fit = measure(window, size, None, scale);
        assert!(fit.image.0 <= largest_view(window).0 + 0.001);
        assert!(fit.image.1 <= largest_view(window).1 + 0.001);
    }
}

/// A picture of one color, as a message carries it.
fn message(ordinal: u64, (width, height): (u32, u32), [r, g, b]: [u8; 3]) -> arco_proto::Item {
    let pixels = [r, g, b, 255].repeat(width as usize * height as usize);
    let bitmap = Bitmap::from_rgba(width, height, pixels).unwrap();
    let png = cpui::ClipboardImage::from_bitmap(&bitmap).unwrap();
    arco_proto::Item {
        id: format!("picture-{ordinal}"),
        ordinal,
        ts: None,
        turn_id: None,
        kind: arco_proto::ItemKind::user(vec![arco_proto::ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(STANDARD.encode(png.png())),
            uri: None,
        }]),
    }
}

#[test]
fn a_tool_path_and_its_reply_share_the_first_slide() {
    use crate::inline_images::{Size, Source};
    use arco_proto::{Item, ItemKind};
    let mut timeline = crate::timeline::Timeline::default();
    let call = serde_json::json!({
        "callId":"made", "kind":"read", "name":"imageView", "title":"View image",
        "status":"completed", "content":[], "childThreadIds":[],
        "locations":[{"path":r"C:\work\art.png","line":null}]
    });
    timeline.set(Item {
        id: "made".into(),
        ordinal: 1,
        ts: None,
        turn_id: None,
        kind: ItemKind::ToolCall(serde_json::from_value(call).unwrap()),
    });
    timeline.set(message(2, (2, 2), [1, 2, 3]));
    timeline.set(Item {
        id: "reply".into(),
        ordinal: 3,
        ts: None,
        turn_id: None,
        kind: ItemKind::AgentMessage {
            text: "![same](art.png) ![different](other/art.png)".into(),
            streaming: false,
        },
    });
    let found = slides(&timeline, "fixture", "C:/work");
    assert_eq!(found.len(), 3);
    assert!(matches!(found[1], Slide::Shown(_)));
    let mut opening = Opening::from(still(1, 1));
    opening.key = Some(crate::inline_images::Key {
        cwd: "C:/work".into(),
        source: Source::Reply("art.png".into()),
        size: Size::Reply,
    });
    assert_eq!(slides::position(&found, &opening), Some(0));
}

#[test]
fn the_arrows_lead_through_the_pictures_of_the_conversation() {
    let mut app = crate::render_tests::conversation_fixture();
    app.timeline = Default::default();
    let sizes = [(900, 600), (500, 800), (640, 360)];
    let colors = [[104, 134, 246], [146, 112, 238], [240, 150, 90]];
    for (at, (size, color)) in sizes.into_iter().zip(colors).enumerate() {
        app.timeline.set(message(10 + at as u64, size, color));
    }
    let fonts = assets::fonts(&app.product.prefs);
    let mut run = Run {
        context: Context::new(Theme::light()),
        target: Offscreen::with_fonts(1180., 760., 1.5, &fonts).unwrap(),
        page: Page { app, open: None },
    };
    let found = slides(
        &run.page.app.timeline,
        "codex:fixture",
        "C:/fixture/workspace",
    );
    assert_eq!(found.len(), 3);
    let Slide::Shown(first) = &found[1] else {
        panic!("a message carries its picture");
    };
    run.page.open = Some(first.clone());
    let settle = |run: &mut Run, size: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            run.frames(2);
            let shown = run.nodes().iter().any(|node| node.value() == Some(size));
            if shown || Instant::now() >= deadline {
                assert!(shown, "{size}");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let count = |run: &Run, text: &str| {
        assert!(
            run.nodes().iter().any(|node| node.value() == Some(text)),
            "{text}"
        );
    };
    settle(&mut run, "500 × 800");
    count(&run, "2/3");
    crate::render_tests::save(&run.target, "viewer-steps");
    run.click(assets::t("native.nextImage"));
    settle(&mut run, "640 × 360");
    count(&run, "3/3");
    let next = run
        .find(Role::Button, assets::t("native.nextImage"))
        .unwrap();
    assert!(
        next.is_disabled(),
        "there is nothing after the last picture"
    );
    // The keys do the same. Zoomed in they scroll instead.
    run.context.input.keys.push(Key::Home);
    settle(&mut run, "900 × 600");
    count(&run, "1/3");
    run.shortcut(Shortcut::new('='));
    run.shortcut(Shortcut::new('='));
    assert!(run.zoom().is_some());
    run.context.input.keys.push(Key::Right);
    run.frames(2);
    count(&run, "1/3");
    run.shortcut(Shortcut::new('0'));
    run.context.input.keys.push(Key::Right);
    settle(&mut run, "500 × 800");
    assert_eq!(run.zoom(), None, "each picture opens fitted");
    run.context.input.keys.push(Key::Escape);
    run.frames(2);
    assert!(run.dialog().is_none());
    assert!(run.page.app.viewer.slides.is_empty());
}

#[test]
fn a_click_beside_the_picture_closes_the_viewer() {
    let mut run = open(still(40, 40), (1152., 720.), false);
    let (image, dialog) = (run.image(), run.dialog().unwrap());
    let beside = dialog.x0 + 30.;
    assert!(beside < image.x0, "the frame is wider than the picture");
    // Between the buttons of the toolbar nothing happens.
    let size = (run.nodes().into_iter()).find(|node| node.value() == Some("40 × 40"));
    run.click_at(bounds(&size.unwrap()).center());
    assert!(run.dialog().is_some());
    run.click_at((beside, image.center().1));
    assert!(run.dialog().is_none());
}
