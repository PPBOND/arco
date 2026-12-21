use super::*;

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
                if crate::draw_picture(ui, &self.picture, self.actual, 64., Some(64.)) {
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
fn a_due_retry_keeps_its_attempt_while_other_reads_fill_both_slots() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    images.cache.get_mut(&key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    images.active.insert(("C:/work".into(), "b.png".into()), 0);
    images.active.insert(("C:/work".into(), "c.png".into()), 0);
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
    assert!(images.retry_after().is_none());
    images.finish(("C:/work".into(), "b.png".into()), None);
    images.begin(true);
    images.get("C:/work", "a.png");
    assert_eq!(images.requests(), vec![key.clone()]);
    images.failed(key.clone(), true);
    assert_eq!(images.cache[&key].retry, None);
}
#[test]
fn a_visible_picture_survives_cache_ttl_and_an_idle_picture_expires() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "a.gif");
    let key = images.requests().pop().unwrap();
    images.finish(
        key.clone(),
        Some(FilePreviewContent::Image {
            mime_type: "image/gif".into(),
            base64: "encoded".into(),
        }),
    );
    let original = images.get("C:/work", "a.gif").unwrap();
    images.cache.get_mut(&key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    images.begin(true);
    let current = images.get("C:/work", "a.gif").unwrap();
    assert!(Rc::ptr_eq(&original, &current));
    assert!(images.requests().is_empty());
    images.begin(true);
    images.requests();
    assert!(!images.cache.contains_key(&key));
}
#[test]
fn a_visible_failed_picture_can_be_read_again_after_its_negative_ttl() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.finish(key.clone(), None);
    images.cache.get_mut(&key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    images.begin(true);
    images.get("C:/work", "a.png");
    assert_eq!(images.requests(), vec![key]);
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
fn opening_a_large_local_preview_recovers_pixels_without_growing_the_timeline_cache() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().to_str().unwrap();
    let path = temp.path().join("diagram.png");
    let original = image::RgbaImage::from_pixel(2304, 512, image::Rgba([31, 72, 99, 255]));
    let thumbnail = image::DynamicImage::ImageRgba8(original.clone()).thumbnail(2048, 512);
    let mut data = std::io::Cursor::new(Vec::new());
    thumbnail
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    original
        .write_with_encoder(PngEncoder::new_with_quality(
            std::fs::File::create(&path).unwrap(),
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        ))
        .unwrap();
    let mut images = Images::default();
    images.begin(true);
    images.get(root, "diagram.png");
    let key = images.requests().pop().unwrap();
    images.finish(
        key,
        Some(FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: STANDARD.encode(data.into_inner()),
        }),
    );
    let picture = images.get(root, "diagram.png").unwrap();
    let frame = |picture: &mut Picture| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some((bitmap, _)) = picture.frame(Instant::now(), cpui::Waker::new(|| {})) {
                return bitmap;
            }
            assert!(picture.loading() && Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let small = frame(&mut picture.borrow_mut());
    assert_eq!(small.size().0, 2048);
    let full = frame(&mut images.original(&picture).unwrap());
    assert_eq!(full.size(), original.dimensions());
    assert_eq!(full.rgba(), original.as_raw());
    assert_eq!(frame(&mut picture.borrow_mut()).size(), small.size());
    std::fs::remove_file(path).unwrap();
    assert_eq!(frame(&mut images.original(&picture).unwrap()), small);
}

#[test]
fn background_decoded_pixels_are_charged_before_idle_lru_reclaims_them() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 2048, 2048);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&vec![0; 2048 * 2048 * 4])
            .unwrap();
    }
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "async.png");
    let key = images.requests().pop().unwrap();
    images.finish(
        key.clone(),
        Some(FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: STANDARD.encode(png),
        }),
    );
    let picture = images.get("C:/work", "async.png").unwrap();
    let waker = cpui::Waker::new(|| {});
    assert!(
        picture
            .borrow_mut()
            .frame(Instant::now(), waker.clone())
            .is_none()
    );
    assert!(picture.borrow().loading());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some((bitmap, _)) = picture.borrow_mut().frame(Instant::now(), waker.clone()) {
            assert_eq!(bitmap.size(), (2048, 2048));
            break;
        }
        assert!(Instant::now() < deadline, "Background PNG did not complete");
        std::thread::sleep(Duration::from_millis(1));
    }
    images.requests();
    assert!(images.bytes >= 2048 * 2048 * 4);
    drop(picture);
    images.begin(true);
    images.requests();
    assert!(images.bytes <= BUDGET && !images.cache.contains_key(&key));
}

#[test]
fn decoded_working_images_are_charged_and_reclaimed_when_they_leave_the_view() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "big.png");
    let key = images.requests().pop().unwrap();
    images.finish(
        key.clone(),
        Some(FilePreviewContent::Image {
            mime_type: "image/png".into(),
            base64: "small encoded source".into(),
        }),
    );
    let picture = images.get("C:/work", "big.png").unwrap();
    *picture.borrow_mut() =
        Picture::Still(cpui::Bitmap::from_rgba(2048, 2048, vec![0; 2048 * 2048 * 4]).unwrap());
    images.requests();
    assert!(images.bytes >= 2048 * 2048 * 4);
    drop(picture);
    images.begin(true);
    images.requests();
    assert!(images.bytes <= BUDGET && !images.cache.contains_key(&key));
}
#[test]
fn transient_reads_retry_once_after_a_delay_and_wait_while_disconnected() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "a.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    assert!(images.retry_after().is_some());
    images.cache.get_mut(&key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    images.begin(false);
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
    images.begin(true);
    images.get("C:/work", "a.png");
    assert_eq!(images.requests(), vec![key.clone()]);
    images.failed(key.clone(), true);
    assert!(images.retry_after().is_none());
    images.get("C:/work", "a.png");
    assert!(images.requests().is_empty());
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
fn expanded_thumbnail_viewport_stops_reading_when_full() {
    let mut images = Images::default();
    let mut loads = 0;
    for _ in 0..85 {
        images.begin(true);
        for i in 0..66 {
            images.get("C:/work", &format!("{i}.png"));
        }
        for key in images.requests() {
            loads += 1;
            images.finish(
                key,
                Some(FilePreviewContent::Image {
                    mime_type: "image/png".into(),
                    base64: "encoded".into(),
                }),
            );
        }
    }
    assert_eq!(loads, ENTRY_LIMIT);
    let extra = ("C:/work".to_owned(), "65.png".to_owned());
    images.tool_paths.insert(extra.clone());
    images.preferred = Some(extra.clone());
    images.requests();
    images.begin(true);
    for i in 0..66 {
        images.get("C:/work", &format!("{i}.png"));
    }
    assert_eq!(images.requests(), vec![extra.clone()]);
    images.finish(extra, None);
    images.begin(true);
    images.get("C:/work", "64.png");
    assert_eq!(images.requests().len(), 1);
}

#[test]
fn only_visible_candidates_are_requested_with_two_active_reads_and_bounded_cache() {
    let mut images = Images::default();
    images.begin(true);
    for i in 0..100 {
        images.get("C:/work", &format!("{i}.png"));
    }
    let requests = images.requests();
    assert_eq!(requests.len(), 2);
    assert!(images.requests().is_empty());
    images.begin(true);
    images.get("C:/work", "new.png");
    images.finish(requests[0].clone(), None);
    assert_eq!(
        images.requests(),
        vec![("C:/work".into(), "new.png".into())]
    );
    for i in 0..10 {
        let key = ("C:/work".into(), format!("loaded{i}.png"));
        images.active.insert(key.clone(), 0);
        images.finish(
            key,
            Some(FilePreviewContent::Image {
                mime_type: "image/png".into(),
                base64: "a".repeat(2 * 1024 * 1024),
            }),
        );
        assert!(images.bytes <= BUDGET);
    }
}

#[test]
fn tool_file_urls_keep_absolute_paths_but_reject_network_locations() {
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
    for s in [r"C:\generated\art 1.png", "/tmp/files/image.jpg", "a.webp"] {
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
fn an_expired_retry_leaves_with_the_viewport() {
    let mut images = Images::default();
    images.begin(true);
    images.get("C:/work", "old.png");
    let key = images.requests().pop().unwrap();
    images.failed(key.clone(), true);
    images.cache.get_mut(&key).unwrap().expires = Instant::now() - Duration::from_millis(1);
    images.begin(true);
    assert!(images.requests().is_empty());
    assert!(images.cache.is_empty());
    assert!(images.retry_after().is_none());
}
