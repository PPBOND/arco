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
    app.product.visible = true;
    app.product.agents = agents();
    app.product.agent = "codex".into();
    app.product.projects = vec![arco_proto::Project {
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
    let threads: Vec<_> = (0..512).map(summary).collect();
    let first = threads[0].clone();
    app.upsert(threads);
    app.product.catalog_loaded = true;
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
    let png = include_bytes!("../../desktop/src-tauri/icons/128x128.png");
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png);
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

fn surfaces() -> Vec<Surface> {
    let mut list = vec![
        Surface {
            name: "sidebar-collapse",
            setup: vec![],
            open: vec![Act::Shortcut('b')],
            close: vec![Act::Shortcut('b')],
        },
        Surface {
            name: "search",
            setup: vec![],
            open: vec![Act::Shortcut('k')],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "filters",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec![assets::t("sidebar.filter").into()]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "workspace-files",
            setup: vec![],
            open: vec![Act::State(|app| app.show_workspace("files"))],
            close: vec![Act::State(|app| app.workspace.open = false)],
        },
        Surface {
            name: "workspace-git",
            setup: vec![],
            open: vec![Act::State(|app| app.show_workspace("git"))],
            close: vec![Act::State(|app| app.workspace.open = false)],
        },
        Surface {
            name: "child-drawer",
            setup: vec![],
            open: vec![Act::State(|app| {
                let parent = app.selected.clone();
                app.open_child("codex:child-fixture".into(), Some(parent));
            })],
            close: vec![Act::State(|app| app.close_child())],
        },
        Surface {
            name: "raw-log",
            setup: vec![],
            open: vec![Act::State(|app| app.product.raw_open = true)],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "image-viewer",
            setup: vec![],
            open: vec![Act::Hook(image_hook)],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "confirm-quit",
            setup: vec![],
            open: vec![Act::State(|app| {
                app.product.confirm = Some((
                    "quit",
                    json!({}),
                    "仍有会话或后台任务运行，确认退出？".into(),
                ))
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "ssh-panel",
            setup: vec![],
            open: vec![Act::State(|app| app.ssh.open = true)],
            close: vec![Act::State(|app| app.ssh.open = false)],
        },
        Surface {
            name: "usage-panel",
            setup: vec![],
            open: vec![
                Act::Click(Role::Button, || vec!["用量".into(), "Usage".into()]),
                Act::State(|app| {
                    app.product.conversation_usage = Some((
                        app.selected.clone(),
                        json!({
                            "active":app.selected,"exposure":34260,"limit":60000,
                            "measured":{"input":28920,"output":5340},
                            "models":{"codex / example":{"input":28920,"output":5340}},
                            "policies":[{"agent":"codex","model":"example","spent":34260,
                                         "warning":30000,"limit":90000}]
                        }),
                    ));
                }),
            ],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "model-picker",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec![
                    "gpt-5.5 Medium".into(),
                    "gpt-5.5".into(),
                    "gpt-5.5 · medium".into(),
                    "gpt-5.5 medium".into(),
                ]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "mode-picker",
            setup: vec![],
            open: vec![Act::Click(Role::Button, || {
                vec!["workspace-write".into(), "sandbox".into()]
            })],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "agent-picker",
            setup: vec![Act::State(|app| app.new_thread(None))],
            open: vec![Act::Click(Role::Button, || vec!["Codex".into()])],
            close: vec![Act::Key(Key::Escape)],
        },
        Surface {
            name: "command-completion",
            setup: vec![Act::State(|app| app.product.focus_composer = true)],
            open: vec![Act::Text("/")],
            close: vec![Act::Key(Key::Escape), Act::Key(Key::Backspace)],
        },
        Surface {
            name: "mention-completion",
            setup: vec![Act::State(|app| app.product.focus_composer = true)],
            open: vec![Act::Text("@")],
            close: vec![Act::Key(Key::Escape), Act::Key(Key::Backspace)],
        },
        Surface {
            name: "theme-editor",
            setup: vec![Act::State(|app| {
                app.product.settings_page = Some("appearance".into())
            })],
            open: vec![Act::Hook(|| {
                Box::new(|app, ui| app.edit_theme_named(ui, "ocean", false))
            })],
            close: vec![Act::Key(Key::Escape)],
        },
    ];
    for page in [
        "general",
        "threads",
        "appearance",
        "notifications",
        "agents",
        "voice",
        "remote",
        "about",
    ] {
        let open: fn(&mut Conversation) = match page {
            "general" => |app| app.product.settings_page = Some("general".into()),
            "threads" => |app| app.product.settings_page = Some("threads".into()),
            "appearance" => |app| app.product.settings_page = Some("appearance".into()),
            "notifications" => |app| app.product.settings_page = Some("notifications".into()),
            "agents" => |app| app.product.settings_page = Some("agents".into()),
            "voice" => |app| app.product.settings_page = Some("voice".into()),
            "remote" => |app| app.product.settings_page = Some("remote".into()),
            _ => |app| app.product.settings_page = Some("about".into()),
        };
        list.push(Surface {
            name: Box::leak(format!("settings-{page}").into_boxed_str()),
            setup: vec![],
            open: vec![Act::State(open)],
            close: vec![Act::State(|app| app.product.settings_page = None)],
        });
    }
    list
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return -1.;
    }
    values.sort_by(f64::total_cmp);
    values[values.len() / 2]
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

#[test]
#[ignore]
fn perf_open_close_each_surface() {
    isolate_profile();
    let only = std::env::var("ARCO_PERF_ONLY").ok();
    let rounds: usize = std::env::var("ARCO_PERF_ROUNDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(7);
    // Process-wide caches (icons, product assets, fonts) warm here once for every build alike.
    let mut warm = Bench::new(app());
    let started = Instant::now();
    let (frames, cost) = warm.settle();
    println!(
        "{}",
        json!({"kind":"panel","surface":"initial-window","frames":frames,"frameMs":cost.frame,"buildMs":cost.build,"wallMs":ms(started.elapsed())})
    );
    warm.save("initial-window");
    for surface in surfaces() {
        if only
            .as_deref()
            .is_some_and(|only| !surface.name.contains(only))
        {
            continue;
        }
        let mut samples = Samples::default();
        let mut cold_first = Vec::new();
        let mut cold_build = Vec::new();
        let mut cold_total = Vec::new();
        let mut error = None;
        // Cold: a fresh window per open.
        for round in 0..rounds {
            let mut bench = match prepared(&surface) {
                Ok(bench) => bench,
                Err(message) => {
                    error = Some(message);
                    break;
                }
            };
            match cycle(&mut bench, &surface.open) {
                Ok((first, total, _)) => {
                    cold_first.push(first.frame);
                    cold_build.push(first.build);
                    cold_total.push(total.frame);
                }
                Err(message) => {
                    error = Some(message);
                    break;
                }
            }
            if round == 0 {
                bench.save(&format!("{}-cold-open", surface.name));
            }
        }
        // Warm: one window opened and closed repeatedly.
        let mut snapshots = true;
        if error.is_none() {
            match prepared(&surface) {
                Ok(mut bench) => {
                    for _ in 0..rounds {
                        match cycle(&mut bench, &surface.open) {
                            Ok((first, total, frames)) => {
                                samples.open_first.push(first.frame);
                                samples.open_first_build.push(first.build);
                                samples.open_total.push(total.frame);
                                samples.open_frames.push(frames as f64);
                            }
                            Err(message) => {
                                error = Some(message);
                                break;
                            }
                        }
                        if snapshots {
                            // Frames come faster than real time here, and a frame moves a
                            // transition at most 1/15 s: let a fade-in finish so the picture
                            // shows the panel at rest.
                            for _ in 0..4 {
                                std::thread::sleep(Duration::from_millis(70));
                                bench.frame();
                            }
                            bench.save(&format!("{}-open", surface.name));
                        }
                        match cycle(&mut bench, &surface.close) {
                            Ok((first, total, _)) => {
                                samples.close_first.push(first.frame);
                                samples.close_total.push(total.frame);
                            }
                            Err(message) => {
                                error = Some(message);
                                break;
                            }
                        }
                        if snapshots {
                            bench.save(&format!("{}-closed", surface.name));
                            snapshots = false;
                        }
                    }
                }
                Err(message) => error = Some(message),
            }
        }
        println!(
            "{}",
            json!({
                "kind": "panel", "surface": surface.name, "rounds": rounds,
                "coldFirstMs": median(cold_first), "coldFirstBuildMs": median(cold_build),
                "coldTotalMs": median(cold_total),
                "warmFirstMs": median(samples.open_first),
                "warmFirstBuildMs": median(samples.open_first_build),
                "warmTotalMs": median(samples.open_total),
                "openFrames": median(samples.open_frames),
                "closeFirstMs": median(samples.close_first),
                "closeTotalMs": median(samples.close_total),
                "error": error,
            })
        );
    }
}
