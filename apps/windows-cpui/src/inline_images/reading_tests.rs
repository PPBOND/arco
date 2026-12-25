//! Reading back over the pictures of a reply, which arrive while the page moves under the pointer.
use crate::{
    Conversation,
    backend::{Backend, Command, Update},
    test_driver::Driver,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{App, Ui, accesskit::Role};
use serde_json::json;
use std::{collections::BTreeMap, path::Path, time::Duration};
use tokio::sync::mpsc::UnboundedReceiver;

struct Window(Conversation);

impl App for Window {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

const PICTURES: usize = 4;

struct Reader {
    d: Driver<Window>,
    requests: UnboundedReceiver<Command>,
    /// Whether the computer with the files tells how large pictures are before they are read.
    tells_sizes: bool,
    /// Frames until it has answered.
    late: usize,
    /// How far the wheel turns in a frame.
    wheel: f32,
    waiting: Vec<(usize, u64, serde_json::Value)>,
    /// Frames in which the decoder, a thread of its own, is given the time it needs.
    decoding: usize,
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = Vec::new();
    let mut encoder = png::Encoder::new(&mut png, width, height);
    encoder.set_color(png::ColorType::Grayscale);
    let mut writer = encoder.write_header().unwrap();
    let pixels = vec![200; (width * height) as usize];
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();
    png
}

impl Reader {
    fn new(folder: &Path, tells_sizes: bool, late: usize, wheel: f32) -> Self {
        let mut reply = String::from("The drawings:\n\n");
        for n in 1..=PICTURES {
            let file = folder.join(format!("{n}.png"));
            // Taller and lower than the frame of a picture whose size is not known.
            let size = [(533, 400), (600, 200), (400, 60)][n % 3];
            std::fs::write(&file, png(size.0, size.1)).unwrap();
            let file = file.display().to_string().replace('\\', "/");
            reply += &format!("### {n}. Heading\n\nAbout {n}\n\n![Drawing {n}]({file})\n\n");
        }
        reply += "The end";
        let mut app = crate::render_tests::unscaled(crate::render_tests::conversation_fixture());
        let (backend, requests) = Backend::recording();
        app.backend = Some(backend);
        app.product.connected = true;
        app.timeline = Default::default();
        let mut thread = app.product.thread.clone().unwrap();
        thread.cwd = Some(folder.display().to_string());
        let answer = json!({"id":"reply","ordinal":2,"turnId":"turn","type":"agent_message",
            "text":reply,"streaming":false});
        let asked = json!({"id":"asked","ordinal":1,"turnId":"turn","type":"user_message",
            "content":[{"type":"text","text":"Draw it"}]});
        let page = json!({"thread":thread,"items":[asked,answer],"hasMore":false,"seq":17,
            "options":[],"commands":[],"queue":[],"pendingRequests":[],
            "usage":arco_proto::ThreadUsage::default()});
        let page = serde_json::from_value(page).unwrap();
        app.update_model(Update::opened(app.generation, page));
        app.finish_history_for_test();
        Self {
            d: Driver::with_size(Window(app), 1100., 760.),
            requests,
            tells_sizes,
            late,
            wheel,
            waiting: Vec::new(),
            decoding: 0,
        }
    }

    fn frame(&mut self) {
        self.d.frame();
        while let Ok(command) = self.requests.try_recv() {
            if let Command::Rpc(id, method, params) = command
                && matches!(method, "workspace.inlineImage" | "workspace.imageSizes")
            {
                self.waiting.push((self.late, id, params));
            }
        }
        for (left, ..) in &mut self.waiting {
            *left -= 1;
        }
        let due: Vec<_> = self.waiting.extract_if(.., |asked| asked.0 == 0).collect();
        for (_, id, params) in due {
            let app = &mut self.d.app.0;
            let file = |path: &str| {
                let folder = Path::new(params["cwd"].as_str().unwrap());
                std::fs::read(folder.join(path)).unwrap()
            };
            if let Some(path) = params["path"].as_str() {
                let data = STANDARD.encode(file(path));
                let image = json!({"kind":"image","mimeType":"image/png","base64":data});
                app.receive_reply(id, image);
                self.decoding = 2;
            } else if self.tells_sizes {
                let paths = params["paths"].as_array().unwrap().iter();
                let sizes: Vec<_> = paths
                    .map(|path| {
                        let data = file(path.as_str().unwrap());
                        let side =
                            |at: usize| u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
                        [side(16), side(20)]
                    })
                    .collect();
                app.receive_reply(id, json!({"sizes":sizes}));
            } else {
                let unknown = "Unknown method".to_owned();
                app.update_model(Update::Rejected(id, "bad_request".into(), unknown));
            }
        }
        if self.decoding > 0 {
            self.decoding -= 1;
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Where the texts of the reply are.
    fn places(&self) -> BTreeMap<String, f64> {
        let nodes = self.d.nodes().into_iter();
        let texts = nodes.filter_map(|(_, node)| {
            let text = node.value().or(node.label())?;
            let ours = text.starts_with("About") || text.ends_with("Heading") || text == "The end";
            (node.role() != Role::Button && ours).then(|| Some((text.into(), node.bounds()?.y0)))?
        });
        texts.collect()
    }

    fn pictures(&self) -> usize {
        let label = crate::assets::t("native.previewImage");
        let nodes = self.d.nodes().into_iter();
        nodes
            .filter(|(_, node)| node.label() == Some(label))
            .count()
    }

    /// Turns the wheel up to the start of the reply. What is in view moves as far as it asks for,
    /// and nothing is passed over.
    fn read_back(&mut self) {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut seen: std::collections::BTreeSet<_> = self.places().into_keys().collect();
        while self.pictures() == 0 {
            assert!(std::time::Instant::now() < deadline);
            self.frame();
        }
        let mut worst: f64 = 0.;
        let mut still = 0;
        for step in 0..1500 {
            let before = self.places();
            // Bursts of the wheel with a rest between them, as a finger does it.
            let wheel = if step % 12 < 8 { self.wheel } else { 0. };
            self.d.ctx.input.pointer = Some((650., 300.));
            self.d.ctx.input.scroll = -wheel;
            self.frame();
            let after = self.places();
            seen.extend(after.keys().cloned());
            let moved: Vec<_> = (before.iter())
                .filter_map(|(text, y)| Some(after.get(text)? - y))
                .collect();
            if after.contains_key("### 1. Heading") || after.contains_key("1. Heading") {
                still += 1;
                if still > 20 {
                    break;
                }
                // The start stops the wheel.
                continue;
            }
            assert!(
                !moved.is_empty(),
                "nothing in view stayed in view: {before:?} {after:?}"
            );
            let off = moved.iter().map(|by| (by - f64::from(wheel)).abs());
            // A picture that grows in full view pushes what is on one side of it. Without its size
            // that cannot be helped, but the other side goes on as it was.
            worst = worst.max(if self.tells_sizes {
                off.fold(0., f64::max)
            } else {
                off.fold(f64::MAX, f64::min)
            });
        }
        let (late, speed) = (self.late, self.wheel);
        eprintln!("{late} frames late, {speed} pixels a frame: {worst}");
        assert!(worst < 1.5, "the page jumped by {worst} pixels");
        for n in 1..=PICTURES {
            assert!(seen.contains(&format!("About {n}")), "{seen:?}");
        }
    }
}

/// The wheel is slow and fast, and a picture can come at any moment of its way through the view.
fn read_back(tells_sizes: bool) {
    let folder = tempfile::tempdir().unwrap();
    for wheel in [13., 60.] {
        for late in [1, 3, 5, 8] {
            Reader::new(folder.path(), tells_sizes, late, wheel).read_back();
        }
    }
}

#[test]
fn pictures_have_their_room_before_they_are_read() {
    read_back(true);
}

#[test]
fn a_picture_of_unknown_size_is_not_passed_over() {
    read_back(false);
}
