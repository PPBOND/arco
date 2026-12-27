//! Renders the workspace views from recorded core replies, for side-by-side comparison with the
//! original's screenshots, and times the UI side of each operation. Both tests are ignored: they
//! need `ARCO_REPLIES`, a directory of `{method, params, result}` files recorded from a real core.
//! `ARCO_SNAPSHOT_DIR` receives PNGs; `ARCO_PERF_OUT` receives the timing report.
use super::*;
use crate::backend::Command;
use cpui::{App, Context, Offscreen, Theme};
use std::time::{Duration, Instant};

struct Replies(Vec<(String, Value, Value)>);
impl Replies {
    fn load() -> Self {
        let dir = std::env::var_os("ARCO_REPLIES").expect("ARCO_REPLIES");
        let mut all = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                all.push((
                    value["method"].as_str().unwrap().to_owned(),
                    value["params"].clone(),
                    value["result"].clone(),
                ));
            }
        }
        Self(all)
    }
    fn cwd(&self, tag: &str) -> String {
        self.0
            .iter()
            .find(|(method, params, _)| {
                method == "workspace.gitStatus"
                    && params["cwd"].as_str().is_some_and(|cwd| cwd.ends_with(tag))
            })
            .map(|(_, params, _)| params["cwd"].as_str().unwrap().to_owned())
            .unwrap()
    }
    fn find(&self, method: &str, params: &Value) -> Option<Value> {
        let same = |key: &str, recorded: &Value| {
            let want = &params[key];
            let have = &recorded[key];
            want == have || (want.is_null() && have.is_null())
        };
        self.0
            .iter()
            .filter(|(m, recorded, _)| m == method && same("cwd", recorded))
            .filter(|(_, recorded, _)| same("path", recorded) || method == "workspace.gitCommit")
            .max_by_key(|(_, recorded, _)| {
                usize::from(same("start", recorded)) + usize::from(same("id", recorded))
            })
            .map(|(_, _, result)| result.clone())
    }
}

struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

struct Window {
    page: Page,
    commands: tokio::sync::mpsc::UnboundedReceiver<Command>,
    replies: Replies,
    ctx: Context,
    target: Offscreen,
}
impl Window {
    fn new(width: f32, height: f32) -> Self {
        let mut app = crate::render_tests::conversation_fixture();
        app.product.connected = true;
        let (backend, commands) = crate::backend::Backend::recording();
        app.backend = Some(backend);
        let fonts = assets::fonts(&app.product.prefs);
        let target = Offscreen::with_fonts(width, height, 1.25, &fonts).unwrap();
        let mut window = Self {
            page: Page(app),
            commands,
            replies: Replies::load(),
            ctx: Context::new(Theme::light()),
            target,
        };
        for _ in 0..3 {
            window.frame();
        }
        window
    }
    fn app(&mut self) -> &mut Conversation {
        &mut self.page.0
    }
    fn frame(&mut self) -> Duration {
        let start = Instant::now();
        self.ctx.frame(&mut self.target, &mut self.page);
        start.elapsed()
    }
    /// Answers every queued request; returns the time spent applying the replies.
    fn answer(&mut self) -> (usize, Duration) {
        let mut count = 0;
        let mut spent = Duration::ZERO;
        while let Ok(command) = self.commands.try_recv() {
            let Command::Rpc(id, method, params) = command else {
                continue;
            };
            let Some(result) = self.replies.find(method, &params) else {
                continue;
            };
            let start = Instant::now();
            self.page.0.receive_reply(id, result);
            spent += start.elapsed();
            count += 1;
        }
        (count, spent)
    }
    /// Replies and frames until nothing more is asked; the UI time to settled content.
    fn settle(&mut self) -> Duration {
        let mut spent = Duration::ZERO;
        for _ in 0..12 {
            let (count, reply) = self.answer();
            let start = Instant::now();
            self.page.0.finish_preview();
            spent += start.elapsed() + reply + self.frame();
            if count == 0 {
                break;
            }
        }
        spent
    }
    fn save(&mut self, name: &str) {
        for _ in 0..3 {
            self.answer();
            self.frame();
        }
        let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
            return;
        };
        std::fs::create_dir_all(&directory).unwrap();
        let frame = self.target.snapshot();
        let file =
            std::fs::File::create(std::path::PathBuf::from(directory).join(format!("{name}.png")))
                .unwrap();
        let mut encoder = png::Encoder::new(file, frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let pixels: Vec<u8> = frame
            .pixels
            .iter()
            .flat_map(|value| {
                [
                    (value >> 16) as u8,
                    (value >> 8) as u8,
                    *value as u8,
                    (value >> 24) as u8,
                ]
            })
            .collect();
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    fn head(&mut self) -> String {
        let (commit, _) = self.page.0.workspace.log.row(0).expect("a loaded commit");
        commit["id"].as_str().unwrap().to_owned()
    }
    /// Clicks the first accessible node labelled `label`; returns the time of the two frames.
    fn click(&mut self, label: &str) -> Duration {
        let node = self
            .ctx
            .accessibility()
            .nodes
            .into_iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("no node {label}"))
            .1;
        let bounds = node.bounds().unwrap();
        self.ctx.input.pointer = Some((
            ((bounds.x0 + bounds.x1) / 2.) as f32,
            ((bounds.y0 + bounds.y1) / 2.) as f32,
        ));
        (self.ctx.input.pressed, self.ctx.input.down) = (true, true);
        let mut spent = self.frame();
        self.ctx.input.pressed = false;
        (self.ctx.input.released, self.ctx.input.down) = (true, false);
        spent += self.frame();
        self.ctx.input.released = false;
        spent
    }
    fn scroll(&mut self, at: (f32, f32), delta: f32, frames: usize) -> Vec<f64> {
        let mut times = Vec::new();
        for _ in 0..frames {
            self.ctx.input.pointer = Some(at);
            self.ctx.input.scroll = delta;
            times.push(self.frame().as_secs_f64() * 1000.);
            self.ctx.input.scroll = 0.;
            self.answer();
        }
        times
    }
}

/// The original's screenshots are 1440 × 900 device pixels at 120 DPI.
const WIDTH: f32 = 1152.;
const HEIGHT: f32 = 720.;

#[test]
#[ignore = "needs ARCO_REPLIES recorded from a core"]
fn workspace_parity_snapshots() {
    let mut w = Window::new(WIDTH, HEIGHT);
    let cwd = w.replies.cwd("fixture/workspace");
    w.app().show_workspace_at("files", cwd.clone());
    capture_file_views(&mut w);
    w.settle();
    w.save("native-file-history");
    w.app().read_file("README.md".into());
    w.settle();
    w.save("native-markdown-preview");
    w.app().workspace.source = true;
    w.settle();
    w.save("native-markdown-source");
    w.app().workspace.source = false;
    w.app().read_file("attachment.png".into());
    w.settle();
    w.save("native-file-png");
    w.app().read_file("preview.gif".into());
    w.settle();
    w.save("native-file-gif");
    w.app().open_file_target(FileTarget::File {
        path: "sample.txt".into(),
        blame: true,
    });
    w.settle();
    w.save("native-git-blame");
    w.app().workspace.source = false;
    w.app().show_workspace_at("changes", cwd.clone());
    w.settle();
    w.save("native-git-changes");
    w.app().workspace.selection = Some(("old".into(), 2, 2));
    w.app().workspace.note = "Review the old line".into();
    w.settle();
    w.save("native-diff-comment");
    w.app().workspace.selection = None;
    w.app().workspace.note.clear();
    w.app().show_workspace_at("history", cwd.clone());
    w.settle();
    w.save("native-git-history");
    let head = w.head();
    w.app().open_commit(head.clone());
    w.settle();
    w.save("native-git-commit");
    w.app()
        .read_diff("sample.txt".into(), Some("sample.txt".into()), Some(head));
    w.settle();
    w.save("native-git-commit-diff");
    w.app().show_workspace_at("graph", cwd);
    w.settle();
    w.save("native-git-graph");
}

fn capture_file_views(w: &mut crate::workspace::parity_tests::Window) {
    w.settle();
    w.save("native-files");
    w.app().read_file("sample.txt".into());
    w.settle();
    w.save("native-file-source");
    let (theme, wrap) = {
        let prefs = &w.app().product.prefs;
        (prefs["theme"].clone(), prefs["codeWrap"].clone())
    };
    w.app().product.prefs["theme"] = json!("dark");
    w.settle();
    w.save("native-file-source-dark");
    w.app().product.prefs["codeWrap"] = json!(false);
    w.settle();
    w.save("native-file-source-nowrap-dark");
    w.app().product.prefs["theme"] = json!("light");
    w.settle();
    w.save("native-file-source-nowrap");
    w.app().product.prefs["theme"] = theme;
    w.app().product.prefs["codeWrap"] = wrap;
    w.settle();
    w.app().toggle_file_history();
}

fn stats(values: &mut [f64]) -> Value {
    values.sort_by(f64::total_cmp);
    let at = |p: f64| values[((values.len() - 1) as f64 * p).round() as usize];
    json!({"n":values.len(),"median":(at(0.5)*100.).round()/100.,"p95":(at(0.95)*100.).round()/100.})
}

#[test]
#[ignore = "needs ARCO_REPLIES recorded from a core"]
fn workspace_ui_timings() {
    let reps = std::env::var("ARCO_PERF_REPS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let mut report = serde_json::Map::new();
    let mut record = |name: &str, ms: f64| {
        report
            .entry(name.to_owned())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .unwrap()
            .push(json!(ms));
    };
    let mut scrolls: BTreeMap<&str, Vec<f64>> = BTreeMap::new();
    for _ in 0..reps {
        let mut w = Window::new(WIDTH, HEIGHT);
        let big = w.replies.cwd("bigrepo");
        time_files(&mut w, &big, &mut record, &mut scrolls);
        time_history(&mut w, &big, &mut record, &mut scrolls);
        time_reopen(&mut w, &big, &mut record);
    }
    let mut out = serde_json::Map::new();
    for (name, values) in report {
        let mut values: Vec<f64> = values
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_f64().unwrap())
            .collect();
        out.insert(name, stats(&mut values));
    }
    for (name, mut values) in scrolls {
        out.insert(format!("{name} (frame)"), stats(&mut values));
    }
    let text = serde_json::to_string_pretty(&out).unwrap();
    println!("{text}");
    if let Some(path) = std::env::var_os("ARCO_PERF_OUT") {
        std::fs::write(path, text).unwrap();
    }
}

fn milliseconds(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.
}
fn time_files(
    w: &mut Window,
    big: &str,
    record: &mut impl FnMut(&str, f64),
    scrolls: &mut BTreeMap<&str, Vec<f64>>,
) {
    let start = Instant::now();
    w.app().show_workspace_at("files", big.to_owned());
    let open = start.elapsed() + w.settle();
    record("open files panel", milliseconds(open));
    w.click("assets");
    w.settle();
    let start = Instant::now();
    w.click("big");
    let expand = start.elapsed() + w.settle();
    record("expand 2000-entry folder", milliseconds(expand));
    scrolls
        .entry("scroll file tree")
        .or_default()
        .extend(w.scroll((1000., 400.), 240., 30));
    let start = Instant::now();
    w.app().read_file("src/big.rs".into());
    record(
        "open 20k-line file",
        milliseconds(start.elapsed() + w.settle()),
    );
    scrolls
        .entry("scroll highlighted file")
        .or_default()
        .extend(w.scroll((800., 400.), 600., 40));
    highlight_cost(w, record, scrolls);
    let start = Instant::now();
    w.app().open_file_target(FileTarget::File {
        path: "src/big.rs".into(),
        blame: true,
    });
    record("open blame", milliseconds(start.elapsed() + w.settle()));
}
fn highlight_cost(
    w: &mut Window,
    record: &mut impl FnMut(&str, f64),
    scrolls: &mut BTreeMap<&str, Vec<f64>>,
) {
    let source = &w.app().workspace.code.source;
    record("rows highlighted while drawing", source.on_demand as f64);
    record(
        "ms per row highlighted while drawing",
        source.on_demand_time.as_secs_f64() * 1000. / source.on_demand.max(1) as f64,
    );
    let all = &w.app().workspace.lines;
    let lines = all[all.len() / 2..]
        .iter()
        .take(500)
        .cloned()
        .collect::<Vec<_>>();
    record(
        "ms per row highlighted in bulk",
        crate::code_view::SourceRuns::bulk_ms_per_line(&lines, "rust"),
    );
    // With every line highlighted, the next scroll reaches rows never drawn, then returns
    // over drawn ones, telling first-draw cost apart from highlighting.
    let lines = w.app().workspace.lines.clone();
    w.app().workspace.code.source.highlight_all(&lines);
    scrolls
        .entry("scroll undrawn highlighted rows")
        .or_default()
        .extend(w.scroll((800., 400.), 600., 40));
    scrolls
        .entry("scroll pre-highlighted file")
        .or_default()
        .extend(w.scroll((800., 400.), -600., 40));
}
fn time_history(
    w: &mut Window,
    big: &str,
    record: &mut impl FnMut(&str, f64),
    scrolls: &mut BTreeMap<&str, Vec<f64>>,
) {
    let start = Instant::now();
    w.app().show_workspace_at("changes", big.to_owned());
    record(
        "open changes + 1800-line diff",
        milliseconds(start.elapsed() + w.settle()),
    );
    scrolls
        .entry("scroll diff")
        .or_default()
        .extend(w.scroll((800., 400.), 600., 40));
    let start = Instant::now();
    w.app().show_workspace_at("graph", big.to_owned());
    record(
        "open history graph",
        milliseconds(start.elapsed() + w.settle()),
    );
    scrolls
        .entry("scroll history graph")
        .or_default()
        .extend(w.scroll((900., 400.), 600., 40));
    let head = w.head();
    let start = Instant::now();
    w.app().open_commit(head);
    record("open commit", milliseconds(start.elapsed() + w.settle()));
}
fn time_reopen(w: &mut Window, big: &str, record: &mut impl FnMut(&str, f64)) {
    // The baseline replay: close the drawer and open changes again, timed to
    // the first frame that shows diff rows.
    w.app().workspace.open = false;
    w.frame();
    let start = Instant::now();
    w.app().show_workspace_at("changes", big.to_owned());
    let mut spent = start.elapsed() + w.frame();
    for _ in 0..12 {
        if !w.app().workspace.patch.rows.is_empty() {
            break;
        }
        let (_, reply) = w.answer();
        spent += reply + w.frame();
    }
    record("reopen changes to first diff frame", milliseconds(spent));
    w.settle();
    let fix = w.replies.cwd("fixture/workspace");
    w.app().show_workspace_at("files", fix);
    w.settle();
    let start = Instant::now();
    w.app().read_file("README.md".into());
    record(
        "open markdown preview",
        milliseconds(start.elapsed() + w.settle()),
    );
}
