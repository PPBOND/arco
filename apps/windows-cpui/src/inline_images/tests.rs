use super::*;

impl Images {
    /// A frame of a conversation on this computer.
    fn frame(&mut self) {
        self.begin(true, false, 1.);
    }

    pub(crate) fn get(&mut self, cwd: &str, path: &str) -> Option<Rc<RefCell<Picture>>> {
        match self.reply(cwd, path).0 {
            Preview::Picture(picture) => Some(picture),
            _ => None,
        }
    }

    fn expire(&mut self, key: &Key) {
        self.cache.get_mut(key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    }
}

fn shown(path: &str) -> Key {
    Key {
        cwd: "C:/work".into(),
        source: Source::Reply(path.into()),
        size: Size::Reply,
    }
}

fn png(base64: impl Into<String>) -> Option<FilePreviewContent> {
    Some(FilePreviewContent::Image {
        mime_type: "image/png".into(),
        base64: base64.into(),
        full_size: None,
    })
}

/// Waits for the image worker.
fn decoded(picture: &RefCell<Picture>) -> cpui::Bitmap {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let mut picture = picture.borrow_mut();
        if let Some((bitmap, _)) = picture.frame(Instant::now(), cpui::Waker::new(|| {})) {
            return bitmap;
        }
        assert!(picture.loading() && Instant::now() < deadline);
        drop(picture);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn asynchronously_loaded_images_keep_fit_and_actual_size_in_real_frames() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use cpui::accesskit::Role;
    struct Page {
        picture: RefCell<Picture>,
        actual: bool,
    }
    impl cpui::App for Page {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            crate::assets::set_current(&serde_json::json!({"language":"en"}), false);
            ui.column().fill().children(|ui| {
                if crate::draw_picture(ui, &self.picture, self.actual, 64., Some(64.)).is_some() {
                    self.actual = !self.actual;
                }
            });
        }
    }
    let mut driver = crate::test_driver::Driver::with_size(
        Page {
            picture: RefCell::new(Picture::Encoded {
                mime: "image/png".into(),
                data: STANDARD.encode(include_bytes!("../../../desktop/icons/128x128.png")),
            }),
            actual: false,
        },
        320.,
        240.,
    );
    let label = crate::assets::t("native.previewImage");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !driver
        .nodes()
        .iter()
        .any(|(_, node)| node.role() == Role::Button && node.label() == Some(label))
    {
        assert!(
            Instant::now() < deadline,
            "The decoded picture did not become visible"
        );
        std::thread::sleep(Duration::from_millis(1));
        driver.frame();
    }
    let fit = driver.node(Role::Button, label).bounds().unwrap();
    assert_eq!((fit.x1 - fit.x0, fit.y1 - fit.y0), (64., 64.));
    driver.click(Role::Button, label);
    driver.frame();
    assert!(driver.app.actual);
    let actual = driver.node(Role::Button, label).bounds().unwrap();
    assert_eq!((actual.x1 - actual.x0, actual.y1 - actual.y0), (128., 128.));
}

#[test]
fn image_captions_keep_surrounding_format_and_outer_links() {
    use crate::document::{Block, markdown};
    let blocks = markdown("**before ![art](a.png) after**");
    assert!(
        matches!(&blocks[0],Block::Paragraph(runs,_) if runs.iter().any(|run|run.text=="art" && run.bold))
    );
    let blocks = markdown("# *![art](a.png)*");
    assert!(
        matches!(&blocks[0],Block::Paragraph(runs,_) if runs.iter().any(|run|run.text=="art" && run.italic && run.heading))
    );
    let blocks = markdown("[![build](https://img/badge.png)](https://example.com)");
    assert!(
        matches!(&blocks[0],Block::Paragraph(runs,_) if runs.iter().any(|run|run.link.as_deref()==Some("https://example.com")))
    );
    assert_eq!(blocks.len(), 1);
}

#[test]
fn a_label_that_only_repeats_the_image_path_leaves_the_preview_alone() {
    use crate::document::{Block, markdown};
    let text = |blocks: &[Block]| {
        blocks
            .iter()
            .filter_map(|block| match block.content() {
                Block::Paragraph(runs, _) => {
                    Some(runs.iter().map(|run| run.text.as_str()).collect::<String>())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let images = |blocks: &[Block]| {
        blocks
            .iter()
            .filter(|block| matches!(block.content(), Block::InlineImage { .. }))
            .count()
    };
    for source in [
        "- [C:\\Users\\a\\diagrams\\01-basics.png](C:\\Users\\a\\diagrams\\01-basics.png)",
        "- [01-basics.png](diagrams/01-basics.png)",
        "![](diagrams/01-basics.png)",
        "![01-basics.png](diagrams/01-basics.png)",
    ] {
        let blocks = markdown(source);
        assert!(text(&blocks).iter().all(String::is_empty), "{source}");
        assert_eq!(images(&blocks), 1, "{source}");
    }
    // A list item of an image alone carries its marker beside the preview.
    let blocks = markdown("- [a.png](a.png)\n- [b.png](b.png)");
    assert_eq!(text(&blocks).len(), 0);
    assert!(blocks.iter().all(|block| {
        block
            .markup()
            .is_some_and(|markup| !markup.markers.is_empty())
    }));
    // Words that say something stay.
    let blocks = markdown("See [the layout](diagrams/01-basics.png).");
    assert_eq!(text(&blocks), ["See the layout."]);
    assert_eq!(images(&blocks), 1);
    assert_eq!(crate::document::image_name("C:\\a\\b.png"), "b.png");
    // HTML comments say nothing to the reader, on their own line or inside one.
    let blocks = markdown("Done.\n\n<!--next: tidy\nthe captions-->\n\nAfter <!-- note --> this.");
    assert_eq!(text(&blocks), ["Done.", "After  this."]);
}
#[test]
fn image_labels_stay_in_paragraphs_and_table_cells_before_their_previews() {
    use crate::document::{Block, markdown};
    let blocks = markdown("before ![art](a.png) after [doc](b.gif)");
    assert!(
        matches!(&blocks[0],Block::Paragraph(runs,_) if runs.iter().map(|run|run.text.as_str()).collect::<String>()=="before art after doc")
    );
    assert!(matches!(&blocks[1],Block::InlineImage {path,..} if path=="a.png"));
    assert!(matches!(&blocks[2],Block::InlineImage {path,..} if path=="b.gif"));
    let blocks = markdown("| A | B |\n| --- | --- |\n| left ![art](a.png) right | next |\n");
    assert!(
        matches!(blocks[1].content(),Block::Table(cells,false) if cells[0].iter().map(|run|run.text.as_str()).collect::<String>()=="left art right")
    );
    assert!(matches!(&blocks[2],Block::InlineImage {path,..} if path=="a.png"));
}
#[test]
fn local_candidates_include_agent_output_but_reject_network_paths() {
    for root in ["/", "C:\\"] {
        assert_eq!(local_path(root, "a.png").as_deref(), Some("a.png"));
    }
    assert!(local_path("", "a.png").is_none());
    assert!(!candidate("png"));
    assert_eq!(
        local_path("C:/work", "./images/a%20b.PNG"),
        Some("images/a b.PNG".into())
    );
    assert_eq!(local_path("C:/work", "c:/WORK/a.gif"), Some("a.gif".into()));
    assert_eq!(
        local_path(
            "C:/work",
            "file:///C:/Users/demo/.gemini/antigravity-cli/brain/id/test%20file.jpg"
        )
        .as_deref(),
        Some("C:/Users/demo/.gemini/antigravity-cli/brain/id/test file.jpg")
    );
    assert_eq!(
        local_path("/work", "file:///Users/demo/out.jpg").as_deref(),
        Some("/Users/demo/out.jpg")
    );
    assert_eq!(
        local_path("C:/work", "../a.png").as_deref(),
        Some("../a.png")
    );
    assert_eq!(
        local_path("", "D:/other/a.png").as_deref(),
        Some("D:/other/a.png")
    );
    assert_eq!(
        local_path("C:/work", "C:/work2/a.png").as_deref(),
        Some("C:/work2/a.png")
    );
    for href in [
        "https://example.org/a.png",
        "//host/a.png",
        "file://host/a.png",
        "%2f%2fhost/share/a.png",
        "C:/work/file:stream.png",
        "data:image/png;base64,x",
        "a.svg",
        "a%00.png",
    ] {
        assert!(local_path("C:/work", href).is_none(), "{href}");
    }
}

#[test]
fn tool_file_urls_keep_absolute_paths_but_reject_network_locations() {
    assert_eq!(
        tool_file_url("file:///tmp/100%25.png").as_deref(),
        Some("/tmp/100%.png")
    );
    assert_eq!(
        tool_file_url("file:///C:/generated/a%201.png").as_deref(),
        Some("C:/generated/a 1.png")
    );
    assert_eq!(
        tool_file_url("file:///tmp/a.png").as_deref(),
        Some("/tmp/a.png")
    );
    for path in [
        "file://server/share/a.png",
        "file:///%5Cserver/a.png",
        "https://example.com/a.png",
        "file:///tmp/a.svg",
    ] {
        assert!(tool_file_url(path).is_none(), "{path}");
    }
}

#[test]
fn only_raster_tool_paths_can_request_host_previews() {
    for s in [
        r"C:\generated\art 1.png",
        "/tmp/files/image.jpg",
        "100%.webp",
    ] {
        assert!(tool_path(s), "{s}");
    }
    for s in [
        r"\\host\image.png",
        "https://external/img.png",
        "../a.png",
        "a.png:stream.png",
        "secret.txt",
        "a.svg",
        "file:///hidden.jpg",
    ] {
        assert!(!tool_path(s), "{s}");
    }
}

#[test]
fn size_batches_stay_bounded_and_keep_paths_with_their_folder() {
    let mut images = Images::default();
    for i in 0..SIZES {
        images.expect("/a", &format!("{i}.png"));
    }
    images.expect("/b", "end.png");
    assert!(images.measure().is_none());
    images.frame();
    let mut count = 0;
    while let Some((params, keys)) = images.measure() {
        assert!((1..=64).contains(&keys.len()));
        for (key, path) in keys.iter().zip(params["paths"].as_array().unwrap()) {
            assert_eq!(params["cwd"], key.cwd);
            assert_eq!(key.source, Source::Reply(path.as_str().unwrap().into()));
        }
        count += keys.len();
        if params["cwd"] == "/b" {
            assert_eq!(params["paths"], json!(["end.png"]));
            assert_eq!(count, SIZES);
        }
    }
    assert_eq!(count, SIZES);
}

#[test]
fn a_stale_picture_waits_for_a_free_slot_after_returning_to_view() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "old.png");
    let key = images.requests().pop().unwrap();
    images.finish(key.clone(), png("old"));
    assert!(images.copy_of(&key).is_some());
    images.expire(&key);
    assert!(images.copy_of(&key).is_none());
    images.frame();
    for i in 0..READS {
        images.get("C:/work", &format!("{i}.png"));
    }
    let busy = images.requests();
    images.frame();
    assert!(images.get("C:/work", "old.png").is_some());
    assert!(images.requests().is_empty());
    images.finish(busy[0].clone(), None);
    images.frame();
    assert!(images.get("C:/work", "old.png").is_some());
    assert_eq!(images.requests(), [key.clone()]);
    images.finish(
        key.clone(),
        Some(FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: "old".into(),
            full_size: Some((800, 600)),
        }),
    );
    assert_eq!(images.known_size(&key), Some((800, 600)));
    images.frame();
    images.get("C:/work", "old.png");
    assert!(images.requests().is_empty());
}

#[test]
fn a_due_retry_keeps_its_attempt_while_other_reads_fill_the_slots() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    images.expire(&key);
    for path in ["b.png", "c.png", "d.png", "e.png"] {
        images.active.insert(shown(path), 0);
    }
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
    assert!(images.retry_after().is_none());
    images.finish(shown("b.png"), None);
    images.frame();
    images.get("C:/work", "a.png");
    assert_eq!(images.requests(), vec![key.clone()]);
    images.failed(key.clone(), true);
    assert_eq!(images.cache[&key].retry, None);
}

#[test]
fn an_old_picture_stays_on_show_while_its_file_is_read_again() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "a.gif");
    let key = images.requests().pop().unwrap();
    images.finish(key.clone(), png("first"));
    let first = images.get("C:/work", "a.gif").unwrap();
    images.expire(&key);
    // Nothing is read while the reader looks at it.
    images.frame();
    assert!(Rc::ptr_eq(&first, &images.get("C:/work", "a.gif").unwrap()));
    assert!(images.requests().is_empty());

    let back = |images: &mut Images| {
        images.frame();
        images.frame();
        images.get("C:/work", "a.gif").unwrap()
    };
    assert!(Rc::ptr_eq(&first, &back(&mut images)));
    assert_eq!(images.requests(), vec![key.clone()]);
    // The same bytes leave the picture alone, and so does a failed look.
    images.finish(key.clone(), png("first"));
    assert!(Rc::ptr_eq(&first, &back(&mut images)));
    assert!(images.requests().is_empty());
    images.expire(&key);
    back(&mut images);
    images.requests();
    images.read_error(key.clone(), false, "gone".into());
    assert!(Rc::ptr_eq(&first, &back(&mut images)));

    images.expire(&key);
    back(&mut images);
    images.requests();
    images.finish(key, png("second"));
    assert!(!Rc::ptr_eq(&first, &back(&mut images)));
}

#[test]
fn a_visible_failed_picture_can_be_read_again_after_its_negative_ttl() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.finish(key.clone(), None);
    assert!(matches!(images.look(&key), Preview::Failed(_)));
    images.expire(&key);
    images.frame();
    assert!(matches!(images.look(&key), Preview::Failed(_)));
    assert_eq!(images.requests(), vec![key]);
}

#[test]
fn a_smaller_copy_opens_as_the_whole_picture_from_the_disk() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_str().unwrap();
    let path = temp.path().join("diagram.png");
    let original = image::RgbaImage::from_pixel(900, 200, image::Rgba([31, 72, 99, 255]));
    original.save(&path).unwrap();
    let mut small = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(original.clone())
        .thumbnail(192, 192)
        .write_to(&mut small, image::ImageFormat::Png)
        .unwrap();
    let key = Key {
        cwd: root.into(),
        source: Source::Tool(path.to_str().unwrap().into()),
        size: Size::Thumbnail,
    };
    let mut images = Images::default();
    images.frame();
    images.look(&key);
    let (method, params) = images.request(&key);
    assert_eq!(
        (method, params["edge"].as_u64()),
        ("workspace.readFile", Some(192))
    );
    images.requests();
    images.finish(
        key.clone(),
        Some(FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: STANDARD.encode(small.into_inner()),
            full_size: Some((900, 200)),
        }),
    );
    let Preview::Picture(tile) = images.look(&key) else {
        panic!("expected the thumbnail")
    };
    assert_eq!(decoded(&tile).size().0, 192);
    let (whole, size) = images.opening(&key, tile, Act::Open).whole.unwrap();
    assert_eq!(size, (900, 200));
    let read = |images: &mut Images| match images.whole(&whole) {
        Preview::Picture(picture) => picture,
        _ => panic!("expected a file"),
    };
    let picture = decoded(&read(&mut images));
    assert_eq!(picture.size(), original.dimensions());
    assert_eq!(picture.rgba(), original.as_raw());
    assert!(images.requests().is_empty(), "nothing crosses for it");
    std::fs::remove_file(path).unwrap();
    let gone = read(&mut images);
    let deadline = Instant::now() + Duration::from_secs(10);
    while gone.borrow().loading() {
        gone.borrow_mut()
            .frame(Instant::now(), cpui::Waker::new(|| {}));
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(&*gone.borrow(), Picture::Invalid));
}

#[test]
fn another_computer_sends_each_picture_in_the_size_it_shows() {
    let mut images = Images::default();
    let key = |source, size| Key {
        cwd: "C:/work".into(),
        source,
        size,
    };
    let reply = || Source::Reply("a.png".into());
    let tool = || Source::Tool("C:/work/a.png".into());
    images.frame();
    let edge = |images: &Images, key: &Key| {
        let (method, params) = images.request(key);
        (method, params["edge"].as_u64())
    };
    // A picture that stays on this computer comes as it is, except for a thumbnail.
    let local = key(reply(), Size::Reply);
    assert_eq!(edge(&images, &local), ("workspace.inlineImage", None));
    images.begin(true, true, 1.5);
    for (source, size, expected) in [
        (tool(), Size::Thumbnail, 192),
        (reply(), Size::Reply, 1280),
        (reply(), Size::Whole, 4096),
    ] {
        let expected = ("workspace.readFile", Some(expected));
        assert_eq!(edge(&images, &key(source, size)), expected);
    }
    let embedded = Source::Embedded {
        thread: "codex:1".into(),
        ordinal: 7,
        index: 2,
    };
    let (method, params) = images.request(&key(embedded, Size::Attachment));
    assert_eq!(method, "threads.readImage");
    assert_eq!(
        params,
        json!({"threadId": "codex:1", "ordinal": 7, "index": 2, "edge": 480})
    );
    images.begin(true, true, 2.5);
    assert_eq!(edge(&images, &key(reply(), Size::Reply)).1, Some(1920));

    // The whole transfer is not repeated because the reader scrolls back after a minute.
    let remote = key(reply(), Size::Reply);
    images.look(&remote);
    images.requests();
    images.finish(remote.clone(), png("copy"));
    let fresh = images.cache[&remote].expires - Instant::now();
    assert!(fresh > Duration::from_secs(500), "{fresh:?}");
    // The viewer reads the picture itself from there, before anything else.
    images.look(&key(tool(), Size::Thumbnail));
    let whole = key(reply(), Size::Whole);
    assert!(matches!(images.whole(&whole), Preview::Loading(None)));
    assert_eq!(images.requests()[0], whole);
}

#[test]
fn a_picture_that_left_the_cache_keeps_its_place() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "big.png");
    let key = images.requests().pop().unwrap();
    images.finish(key.clone(), png("small encoded source"));
    let picture = images.get("C:/work", "big.png").unwrap();
    let pixels = vec![0; 2560 * 2560 * 4];
    *picture.borrow_mut() = Picture::Still(cpui::Bitmap::from_rgba(2560, 2560, pixels).unwrap());
    images.requests();
    assert!(images.bytes >= 2560 * 2560 * 4, "decoded pixels count");
    drop(picture);
    images.frame();
    images.requests();
    assert!(images.bytes <= BUDGET && !images.cache.contains_key(&key));
    images.frame();
    let size = Some((2560, 2560));
    assert!(matches!(images.look(&key), Preview::Loading(known) if known == size));
}

#[test]
fn transient_reads_retry_once_after_a_delay_and_wait_while_disconnected() {
    let mut images = Images::default();
    images.frame();
    let size = (600, 400);
    images.measured(vec![shown("a.png")], vec![Some(size)]);
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    assert!(matches!(images.look(&key), Preview::Loading(Some(known)) if known == size));
    assert!(images.retry_after().is_some());
    images.expire(&key);
    images.begin(false, false, 1.);
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
    images.frame();
    images.get("C:/work", "a.png");
    assert_eq!(images.requests(), vec![key.clone()]);
    assert!(
        images.retry_after().is_none(),
        "the retry is already in flight"
    );
    images.failed(key.clone(), true);
    assert!(images.retry_after().is_none());
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
}

#[test]
fn a_gallery_reads_what_fits_the_cache_a_few_at_a_time() {
    let mut images = Images::default();
    let mut loads = 0;
    for _ in 0..ENTRY_LIMIT / READS + 8 {
        images.frame();
        for i in 0..ENTRY_LIMIT + 2 {
            images.get("C:/work", &format!("{i}.png"));
        }
        let requests = images.requests();
        assert!(requests.len() <= READS && images.requests().is_empty());
        for key in requests {
            loads += 1;
            images.finish(key, png("encoded"));
        }
    }
    assert_eq!(loads, ENTRY_LIMIT);
    let extra = format!("{}.png", ENTRY_LIMIT + 1);
    images.frame();
    for i in 0..ENTRY_LIMIT + 2 {
        images.get("C:/work", &format!("{i}.png"));
    }
    assert!(matches!(images.look(&shown(&extra)), Preview::Link));
}

#[test]
fn only_what_is_in_view_is_requested_and_the_cache_stays_in_its_budget() {
    let mut images = Images::default();
    images.frame();
    for i in 0..100 {
        images.get("C:/work", &format!("{i}.png"));
    }
    let requests = images.requests();
    assert_eq!(requests.len(), READS);
    images.frame();
    images.get("C:/work", "new.png");
    images.finish(requests[0].clone(), None);
    assert_eq!(images.requests(), vec![shown("new.png")]);
    for i in 0..20 {
        let key = shown(&format!("loaded{i}.png"));
        images.active.insert(key.clone(), 0);
        images.finish(key, png("a".repeat(2 * 1024 * 1024)));
        assert!(images.bytes <= BUDGET);
    }
}

#[test]
fn an_expired_retry_leaves_with_the_viewport() {
    let mut images = Images::default();
    images.frame();
    images.get("C:/work", "old.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    images.expire(&key);
    images.frame();
    assert!(images.requests().is_empty());
    assert!(images.cache.is_empty());
    assert!(images.retry_after().is_none());
}
