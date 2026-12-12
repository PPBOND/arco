use crate::document::Picture;
use arco_proto::rpc::FilePreviewContent;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) type Key = (String, String);
const BUDGET: usize = 12 * 1024 * 1024;
struct Entry {
    picture: Option<Rc<RefCell<Picture>>>,
    bytes: usize,
    expires: Instant,
    used: u64,
    retry: Option<u8>,
}
#[derive(Default)]
pub(crate) struct Images {
    cache: HashMap<Key, Entry>,
    active: HashMap<Key, u8>,
    wanted: Vec<(Key, u8)>,
    seen: HashSet<Key>,
    visible: HashSet<Key>,
    previous: HashSet<Key>,
    online: bool,
    clock: u64,
    bytes: usize,
}
impl Images {
    pub(crate) fn begin(&mut self, online: bool) {
        self.wanted.clear();
        self.seen.clear();
        std::mem::swap(&mut self.previous, &mut self.visible);
        self.visible.clear();
        self.online = online;
    }
    pub(crate) fn get(&mut self, cwd: &str, path: &str) -> Option<Rc<RefCell<Picture>>> {
        let path = local_path(cwd, path)?;
        let key = (cwd.into(), path);
        self.visible.insert(key.clone());
        self.clock += 1;
        let now = Instant::now();
        let retry = self
            .cache
            .get(&key)
            .filter(|entry| entry.expires <= now)
            .and_then(|entry| entry.retry);
        let attempt = retry.unwrap_or(0);
        if retry.is_none() {
            if self.cache.get(&key).is_some_and(|entry| {
                entry.expires <= now && (entry.picture.is_none() || !self.previous.contains(&key))
            }) {
                self.bytes -= self.cache.remove(&key).unwrap().bytes;
            }
            if let Some(entry) = self.cache.get_mut(&key) {
                entry.used = self.clock;
                return entry.picture.clone();
            }
        }
        if self.online
            && !self.active.contains_key(&key)
            && self.wanted.len() < 64
            && self.seen.insert(key.clone())
        {
            self.wanted.push((key, attempt));
        }
        None
    }
    pub(crate) fn requests(&mut self) -> Vec<Key> {
        self.prune();
        let mut requests = Vec::new();
        for (key, attempt) in self
            .wanted
            .drain(..)
            .take(2usize.saturating_sub(self.active.len()))
        {
            if let Some(old) = self.cache.remove(&key) {
                self.bytes -= old.bytes;
            }
            self.active.insert(key.clone(), attempt);
            requests.push(key);
        }
        requests
    }
    pub(crate) fn finish(&mut self, key: Key, result: Option<FilePreviewContent>) {
        if self.active.remove(&key).is_none() {
            return;
        }
        let (picture, bytes) = match result {
            Some(FilePreviewContent::Image { mime_type, base64 })
                if base64.len() <= 6 * 1024 * 1024 =>
            {
                let bytes = base64.len();
                (
                    Some(Rc::new(RefCell::new(Picture::Encoded {
                        mime: mime_type,
                        data: base64,
                    }))),
                    bytes,
                )
            }
            _ => (None, 0),
        };
        if let Some(old) = self.cache.remove(&key) {
            self.bytes -= old.bytes;
        }
        self.bytes += bytes;
        self.cache.insert(
            key,
            Entry {
                picture,
                bytes,
                expires: Instant::now() + Duration::from_secs(30),
                used: self.clock,
                retry: None,
            },
        );
        self.prune();
    }
    pub(crate) fn failed(&mut self, key: Key, transient: bool) {
        let Some(attempt) = self.active.remove(&key) else {
            return;
        };
        let retry = (transient && attempt == 0).then_some(1);
        self.cache.insert(
            key,
            Entry {
                picture: None,
                bytes: 0,
                expires: Instant::now()
                    + if retry.is_some() {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_secs(30)
                    },
                used: self.clock,
                retry,
            },
        );
        self.prune();
    }
    pub(crate) fn retry_after(&self) -> Option<Duration> {
        if !self.online || self.active.len() >= 2 {
            return None;
        }
        self.visible
            .iter()
            .filter_map(|key| self.cache.get(key))
            .filter(|entry| entry.retry.is_some())
            .map(|entry| {
                entry
                    .expires
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1))
            })
            .min()
    }
    fn prune(&mut self) {
        let now = Instant::now();
        self.cache.retain(|key, entry| {
            (entry.picture.is_some() && self.visible.contains(key))
                || entry.retry.is_some()
                || entry.expires > now
        });
        self.bytes = 0;
        for entry in self.cache.values_mut() {
            entry.bytes = entry
                .picture
                .as_ref()
                .map_or(0, |picture| picture.borrow().memory_usage());
            self.bytes = self.bytes.saturating_add(entry.bytes);
        }
        let mut oldest: Vec<_> = self
            .cache
            .iter()
            .map(|(key, entry)| (self.visible.contains(key), entry.used, key.clone()))
            .collect();
        oldest.sort_by_key(|(visible, used, _)| (*visible, *used));
        for (visible, _, key) in oldest {
            if self.cache.len() <= 64 && (self.bytes <= BUDGET || visible) {
                break;
            }
            self.bytes -= self.cache.remove(&key).unwrap().bytes;
        }
    }
    pub(crate) fn hidden(&mut self) {
        self.visible.clear();
        self.previous.clear();
        self.prune();
    }
}

pub(crate) fn decode(text: &str) -> Option<String> {
    let mut out = Vec::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let digit = |b: u8| (b as char).to_digit(16).map(|n| n as u8);
            out.push(digit(*bytes.get(at + 1)?)? * 16 + digit(*bytes.get(at + 2)?)?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}
pub(crate) fn local_path(cwd: &str, href: &str) -> Option<String> {
    if href.len() > 4096 {
        return None;
    }
    let root = cwd.replace('\\', "/");
    let root = root
        .strip_prefix("//?/")
        .unwrap_or(&root)
        .trim_end_matches('/');
    if root.starts_with("//")
        || !(root.starts_with('/')
            || root.as_bytes().get(1) == Some(&b':') && root.as_bytes().get(2) == Some(&b'/'))
    {
        return None;
    }
    let raw = href.split(['#', '?']).next()?.trim();
    let raw = if raw.to_ascii_lowercase().starts_with("file:") {
        let url = reqwest::Url::parse(raw).ok()?;
        if url.host_str().is_some_and(|host| !host.is_empty()) {
            return None;
        }
        url.to_file_path().ok()?.to_string_lossy().into_owned()
    } else {
        decode(raw)?
    };
    let raw = raw.replace('\\', "/");
    let raw = raw.strip_prefix("//?/").unwrap_or(&raw);
    if raw.starts_with("//") || raw.contains('\0') {
        return None;
    }
    let windows = root.as_bytes().get(1) == Some(&b':');
    let prefix = format!("{root}/");
    let inside = if windows {
        raw.get(..prefix.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(&prefix))
    } else {
        raw.starts_with(&prefix)
    };
    let raw = if inside { &raw[prefix.len()..] } else { raw };
    if raw.starts_with('/') || raw.contains(':') {
        return None;
    }
    let mut parts = Vec::new();
    for part in raw.split('/') {
        match part {
            ".." => return None,
            "" | "." => {}
            other => parts.push(other),
        }
    }
    let path = parts.join("/");
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp").then_some(path)
}

pub(crate) fn candidate(href: &str) -> bool {
    let raw = href.split(['#', '?']).next().unwrap_or("");
    if raw.starts_with("//") {
        return false;
    }
    if let Some((scheme, _)) = raw.split_once(':') {
        if scheme.len() != 1 && !scheme.eq_ignore_ascii_case("file") {
            return false;
        }
    }
    decode(raw)
        .and_then(|path| path.rsplit('.').next().map(str::to_ascii_lowercase))
        .is_some_and(|ext| matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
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
                    data: STANDARD
                        .encode(include_bytes!("../../desktop/src-tauri/icons/128x128.png")),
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
        let blocks =
            markdown("Done.\n\n<!--next: tidy\nthe captions-->\n\nAfter <!-- note --> this.");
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
    fn local_candidates_reject_network_parent_and_outside_paths_after_decoding() {
        assert_eq!(
            local_path("C:/work", "./images/a%20b.PNG"),
            Some("images/a b.PNG".into())
        );
        assert_eq!(local_path("C:/work", "c:/WORK/a.gif"), Some("a.gif".into()));
        for href in [
            "https://example.org/a.png",
            "//host/a.png",
            "file://host/a.png",
            "../a.png",
            "%2e%2e/a.png",
            "/outside/a.png",
            "C:/work2/a.png",
            "C:/other/a.png",
            "data:image/png;base64,x",
            "a.svg",
            "a%00.png",
        ] {
            assert!(local_path("C:/work", href).is_none(), "{href}");
        }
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
}
