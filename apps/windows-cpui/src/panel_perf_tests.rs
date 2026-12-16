//! Opens and closes each surface offscreen at 1440 × 900 (120 DPI) with 512 sessions and prints
//! one JSON line per surface. Run on purpose:
//! `native-tests.exe panel_perf_tests --ignored --test-threads=1 --nocapture`.
//! `ARCO_SNAPSHOT_DIR` also saves each surface open, settled and closed as PNG.
use super::*;
use arco_proto::{ConfigCategory, ConfigChoice, ConfigOption, ContentBlock, Item, ItemKind};
use cpui::{Context, FrameOutput, Key, Offscreen, accesskit::Role};
use document::Picture;
use serde_json::{Value, json};
use std::time::Duration;

type Hook = Box<dyn FnOnce(&mut Conversation, &mut Ui<'_>)>;

struct Timed {
    app: Conversation,
    build: Duration,
    hook: Option<Hook>,
}
impl App for Timed {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let started = Instant::now();
        if let Some(hook) = self.hook.take() {
            hook(&mut self.app, ui);
        }
        self.app.render(ui);
        self.build += started.elapsed();
    }
}

#[derive(Clone, Copy, Default)]
struct Cost {
    frame: f64,
    build: f64,
}

struct Bench {
    ctx: Context,
    target: Offscreen,
    app: Timed,
    pointer: (f32, f32),
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.
}

impl Bench {
    fn new(app: Conversation) -> Self {
        let fonts = assets::fonts(&app.product.prefs);
        let (width, height, scale) = snapshot_window();
        let target = Offscreen::with_fonts(width, height, scale, &fonts).unwrap();
        let ctx = Context::new(assets::theme(&app.product.prefs, false));
        Self {
            ctx,
            target,
            app: Timed {
                app,
                build: Duration::ZERO,
                hook: None,
            },
            pointer: (720., 450.),
        }
    }
    fn frame(&mut self) -> (Cost, FrameOutput) {
        self.app.build = Duration::ZERO;
        let started = Instant::now();
        let output = self.ctx.frame(&mut self.target, &mut self.app);
        let cost = Cost {
            frame: ms(started.elapsed()),
            build: ms(self.app.build),
        };
        (cost, output)
    }
    /// Frames until nothing more is due within 250 ms, waiting for timers in between. Returns the
    /// frames drawn and their summed cost; waits are not counted.
    fn settle(&mut self) -> (usize, Cost) {
        let mut total = Cost::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        for frames in 1..=40 {
            let (cost, output) = self.frame();
            total.frame += cost.frame;
            total.build += cost.build;
            let due = output.repaint
                || output
                    .wake
                    .is_some_and(|at| at <= Instant::now() + Duration::from_millis(250));
            if !due || Instant::now() > deadline {
                return (frames, total);
            }
            if let Some(at) = output.wake.filter(|_| !output.repaint) {
                std::thread::sleep(at.saturating_duration_since(Instant::now()));
            }
        }
        (40, total)
    }
    fn find(&self, role: Role, labels: &[&str]) -> Option<(f32, f32)> {
        let nodes = self.ctx.accessibility().nodes;
        for label in labels {
            if let Some(bounds) = nodes
                .iter()
                .find(|(_, n)| n.role() == role && n.label() == Some(label))
                .and_then(|(_, n)| n.bounds())
            {
                return Some((
                    ((bounds.x0 + bounds.x1) / 2.) as f32,
                    ((bounds.y0 + bounds.y1) / 2.) as f32,
                ));
            }
        }
        None
    }
    fn labels(&self, role: Role) -> Vec<String> {
        self.ctx
            .accessibility()
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == role)
            .filter_map(|(_, n)| n.label().map(str::to_owned))
            .take(60)
            .collect()
    }
    fn save(&self, name: &str) {
        let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
            return;
        };
        std::fs::create_dir_all(&directory).unwrap();
        let path = std::path::PathBuf::from(directory).join(format!("{name}.png"));
        let frame = self.target.snapshot();
        let file = std::fs::File::create(path).unwrap();
        let mut encoder = png::Encoder::new(file, frame.width, frame.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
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
        writer.write_image_data(&pixels).unwrap();
    }
    /// Applies one step; returns the cost of the frames it needed before the reacting frame.
    fn act(&mut self, act: &Act) -> Result<Cost, String> {
        let mut before = Cost::default();
        match act {
            Act::State(change) => change(&mut self.app.app),
            Act::Hook(make) => self.app.hook = Some(make()),
            Act::Shortcut(key) => self.ctx.input.shortcuts.push(cpui::Shortcut::command(*key)),
            Act::Key(key) => self.ctx.input.keys.push(*key),
            Act::Text(text) => self.ctx.input.text.push_str(text),
            Act::Click(role, labels) => {
                let labels: Vec<String> = labels();
                let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
                let Some(at) = self.find(*role, &labels) else {
                    return Err(format!(
                        "no {role:?} {labels:?}; have {:?}",
                        self.labels(*role)
                    ));
                };
                self.pointer = at;
                self.ctx.input.pointer = Some(at);
                (self.ctx.input.pressed, self.ctx.input.down) = (true, true);
                let (cost, _) = self.frame();
                before.frame += cost.frame;
                before.build += cost.build;
                (self.ctx.input.released, self.ctx.input.down) = (true, false);
            }
        }
        Ok(before)
    }
}

enum Act {
    State(fn(&mut Conversation)),
    Hook(fn() -> Hook),
    Shortcut(char),
    Key(Key),
    Text(&'static str),
    Click(Role, fn() -> Vec<String>),
}

struct Surface {
    name: &'static str,
    setup: Vec<Act>,
    open: Vec<Act>,
    close: Vec<Act>,
}

fn summary(index: usize) -> ThreadSummary {
    let kinds = [
        "Benchmark small",
        "Benchmark text",
        "Benchmark heavy",
        "Benchmark stream",
    ];
    let title = kinds
        .get(index)
        .map(|title| (*title).to_owned())
        .unwrap_or_else(|| format!("Benchmark catalog {index}"));
    let updated = 1_767_225_600_000_i64 - index as i64 * 60_000;
    serde_json::from_value(json!({
        "id": format!("codex:01a07c95-7d45-7983-a759-{:012x}", index + 1),
        "nativeId": format!("01a07c95-7d45-7983-a759-{:012x}", index + 1),
        "agentId": "codex", "title": title, "cwd": "C:/fixture/workspace", "source": "cli",
        "status": "idle", "updatedAt": updated, "createdAt": updated - 50_000, "live": false,
        "resumable": true, "childCount": usize::from(index == 0), "archived": false
    }))
    .unwrap()
}

fn agents() -> Vec<arco_proto::AgentInfo> {
    let ids = [
        "codex",
        "claude",
        "amp",
        "auggie",
        "pi",
        "codebuddy",
        "cursor",
        "vibe",
        "qwen-code",
        "kimi",
        "goose",
        "copilot",
        "kilo",
        "droid",
        "grok",
        "antigravity",
        "devin",
        "kiro",
        "deepseek",
        "gemini",
        "opencode",
        "cline",
    ];
    ids.iter()
        .map(|id| {
            let kind = match *id {
                "codex" => "codex",
                "claude" => "claude",
                _ => "acp",
            };
            serde_json::from_value(json!({
                "id": id, "name": id[..1].to_uppercase() + &id[1..], "kind": kind,
                "installed": *id == "codex", "path": if *id == "codex" { json!("C:/fixture/codex.exe") } else { Value::Null },
                "version": if *id == "codex" { json!("0.99.0") } else { Value::Null },
                "auth": {"state": "ok", "methods": []},
                "capabilities": {"imageInput": true, "midTurnInput": true, "resume": true, "listSessions": true},
                "rateLimits": if *id == "codex" { json!([{"label":"5h","usedPercent":20}]) } else { json!([]) }
            }))
            .unwrap()
        })
        .collect()
}

fn custom_themes() -> Value {
    let seeds = [
        "#2563eb", "#16a34a", "#dc2626", "#9333ea", "#ea580c", "#0891b2",
    ];
    Value::Array(
        seeds
            .iter()
            .enumerate()
            .map(|(index, seed)| {
                json!({
                    "id": format!("custom-bench-{index}"), "name": format!("Bench {index}"),
                    "appearance": "both",
                    "light": {"background": "#ffffff", "foreground": "#111111", "primary": seed},
                    "dark": {"background": "#101010", "foreground": "#eeeeee", "primary": seed},
                    "overrides": {"light": {}, "dark": {}}
                })
            })
            .collect(),
    )
}

/// The window, `ARCO_SNAPSHOT_SIZE` as `WIDTHxHEIGHT@SCALE` in logical pixels, or the reference
/// 1440 × 900 at 1.25.
fn snapshot_window() -> (f32, f32, f32) {
    let parsed = std::env::var("ARCO_SNAPSHOT_SIZE").ok().and_then(|value| {
        let (size, scale) = value.split_once('@')?;
        let (width, height) = size.split_once('x')?;
        Some((
            width.parse().ok()?,
            height.parse().ok()?,
            scale.parse().ok()?,
        ))
    });
    parsed.unwrap_or((1440., 900., 1.25))
}

fn app() -> Conversation {
    let mut app = Conversation::default();
    let theme = std::env::var("ARCO_SNAPSHOT_THEME").unwrap_or_else(|_| "light".into());
    app.product.prefs = json!({
        "language": "zh", "theme": theme, "themeId": "default", "chatFontSize": 14.0,
        "customThemes": custom_themes(), "projectExpanded": {"C:/fixture/workspace": true}
    });
    app.product.settings = serde_json::to_value(arco_proto::rpc::Settings::default()).unwrap();
    app.product.ready = true;
    app.product.host.visible = true;
    app.product.agents = agents();
    app.product.agent = "codex".into();
    app.product.catalogue.projects = vec![arco_proto::Project {
        path: "C:/fixture/workspace".into(),
        name: "workspace".into(),
        exists: true,
        pinned: false,
        hidden: false,
        added: true,
        thread_count: 512,
        root_thread_count: 512,
        last_activity_at: Some(1_767_225_600_000),
        last_root_activity_at: Some(1_767_225_600_000),
    }];
    populate_catalogue(&mut app);
    let png = include_bytes!("../../desktop/src-tauri/icons/128x128.png");
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
    populate_timeline(app, encoded)
}

fn populate_timeline(mut app: Conversation, encoded: String) -> Conversation {
    app.timeline.set(Item {
        id: "user".into(),
        ordinal: 0,
        ts: None,
        turn_id: None,
        kind: ItemKind::UserMessage {
            content: vec![
                ContentBlock::Text {
                    text: "Inspect the attachment.".into(),
                },
                ContentBlock::Image {
                    mime_type: "image/png".into(),
                    data: Some(encoded),
                    uri: None,
                },
            ],
        },
    });
    for ordinal in 1..40 {
        app.timeline.set(Item {
            id: format!("answer-{ordinal}"),
            ordinal,
            ts: None,
            turn_id: None,
            kind: ItemKind::AgentMessage {
                streaming: false,
                text: format!(
                    "Message {ordinal}\nMixed language · 会话正文与换行。\n\n- item one\n- item `two`"
                ),
            },
        });
    }
    app.snapshot_ready = true;
    app
}

fn populate_catalogue(app: &mut Conversation) {
    let threads: Vec<_> = (0..512).map(summary).collect();
    let first = threads[0].clone();
    app.upsert(threads);
    app.product.catalogue.loaded = true;
    app.selected = first.id.clone();
    app.product.thread = Some(first);
    let option = |id: &str, category, choices: &[&str]| ConfigOption {
        id: id.into(),
        name: id.into(),
        description: None,
        category,
        current_value: choices[0].into(),
        choices: choices
            .iter()
            .map(|value| ConfigChoice {
                value: (*value).into(),
                name: (*value).into(),
                description: Some(format!("{value} description")),
                group: None,
                danger: false,
            })
            .collect(),
    };
    app.product.options = vec![
        option(
            "model",
            ConfigCategory::Model,
            &["gpt-5.5", "gpt-5.5-mini", "gpt-5.4", "gpt-5.3-codex", "o4"],
        ),
        option(
            "reasoning",
            ConfigCategory::ThoughtLevel,
            &["medium", "low", "high", "xhigh"],
        ),
        option(
            "sandbox",
            ConfigCategory::Mode,
            &["workspace-write", "read-only", "danger-full-access"],
        ),
    ];
}

fn image_hook() -> Hook {
    Box::new(|app, ui| {
        use base64::Engine;
        let data = base64::engine::general_purpose::STANDARD
            .encode(include_bytes!("../../desktop/src-tauri/icons/128x128.png"));
        let picture = Picture::Encoded {
            mime: "image/png".into(),
            data,
        };
        app.viewer
            .open(ui, std::rc::Rc::new(std::cell::RefCell::new(picture)));
    })
}

#[derive(Default)]
struct Samples {
    open_first: Vec<f64>,
    open_first_build: Vec<f64>,
    open_total: Vec<f64>,
    open_frames: Vec<f64>,
    close_first: Vec<f64>,
    close_total: Vec<f64>,
}

/// Runs the steps and the frames that follow until settled.
fn cycle(bench: &mut Bench, acts: &[Act]) -> Result<(Cost, Cost, usize), String> {
    let mut before = Cost::default();
    for act in acts {
        let cost = bench.act(act)?;
        before.frame += cost.frame;
        before.build += cost.build;
        if !std::ptr::eq(act, acts.last().unwrap()) {
            let (cost, _) = bench.frame();
            before.frame += cost.frame;
            before.build += cost.build;
        }
    }
    let (first, _) = bench.frame();
    let (frames, rest) = bench.settle();
    let total = Cost {
        frame: before.frame + first.frame + rest.frame,
        build: before.build + first.build + rest.build,
    };
    Ok((first, total, frames + 1))
}

fn prepared(surface: &Surface) -> Result<Bench, String> {
    let mut bench = Bench::new(app());
    bench.settle();
    for act in &surface.setup {
        bench.act(act)?;
        bench.frame();
        bench.settle();
    }
    Ok(bench)
}

fn isolate_profile() {
    let root = std::env::temp_dir().join(format!("arco-perf-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    // SAFETY: the perf tests run alone with one test thread.
    unsafe {
        for key in ["HOME", "USERPROFILE", "ARCO_HOME"] {
            std::env::set_var(key, &root);
        }
        std::env::set_var("APPDATA", root.join("appdata"));
        std::env::set_var("LOCALAPPDATA", root.join("localappdata"));
    }
}

#[path = "panel_perf_tests/surfaces.rs"]
mod surfaces;
use surfaces::*;
#[path = "panel_perf_tests/benchmarks.rs"]
mod benchmarks;
