//! Conversation performance on large histories, offscreen at the reference window: 1440 × 900
//! physical pixels at 120 DPI. Run on purpose with `--ignored perf_`; each test prints one
//! `PERF {json}` line. With `ARCO_SNAPSHOT_DIR`, `perf_snapshots` writes the frames that must
//! stay identical across optimizations.

use super::*;
use arco_proto::{
    ContentBlock, Item, ItemKind, StopReason, ToolCall, ToolContent, ToolKind, ToolStatus,
    rpc::ThreadOpenResult,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use cpui::{Context, FrameOutput, FrameTimes, Offscreen, Theme};
use serde_json::{Value, json};
use std::time::Duration;

const WIDTH: f32 = 1152.;
const HEIGHT: f32 = 720.;
const SCALE: f32 = 1.25;
const FRAME: Duration = Duration::from_micros(16_667);
const RUNS: usize = 5;

pub(crate) fn compare(name: &str, mut sample: impl FnMut(bool) -> Duration) {
    let mut values = [Vec::new(), Vec::new()];
    for i in 0..10 {
        for fast in [i % 2 == 1, i % 2 == 0] {
            let elapsed = sample(fast);
            if i != 0 {
                values[fast as usize].push(elapsed.as_secs_f64() * 1000.);
            }
        }
    }
    println!(
        "PERF {}",
        json!({"test":name,"before_ms":stats(&values[0]),"after_ms":stats(&values[1]),"samples_ms":values})
    );
}

const LATIN: [&str; 6] = [
    "The scheduler keeps each worker busy until the queue drains",
    "Every retry doubles the wait and logs the failing request",
    "Rendering stays on the main thread while parsing moves away",
    "The cache keeps recent entries and evicts the oldest first",
    "A short summary of the change follows the detailed notes",
    "Tests cover the empty, single and overflowing cases",
];
const CJK: [&str; 6] = [
    "调度器会让每个工作线程保持忙碌，直到队列清空",
    "每次重试都会把等待时间加倍，并记录失败的请求",
    "渲染留在主线程，解析工作移到后台线程完成",
    "缓存保留最近的条目，先淘汰最早写入的数据",
    "变更摘要放在详细说明之后，方便快速浏览",
    "测试覆盖了空输入、单个元素和溢出三种情况",
];

fn prose(seed: usize, sentences: usize) -> String {
    let mut text = String::new();
    for n in 0..sentences {
        let k = seed.wrapping_mul(7).wrapping_add(n * 3);
        if n > 0 {
            text.push(' ');
        }
        if (seed + n).is_multiple_of(3) {
            text.push_str(CJK[k % CJK.len()]);
            text.push_str("（第 ");
            text.push_str(&(seed + n).to_string());
            text.push_str(" 项）。");
        } else {
            text.push_str(LATIN[k % LATIN.len()]);
            text.push_str(&format!(" in step {} with `item_{}`.", seed + n, k % 97));
        }
    }
    text
}

/// A single answer with explicit line breaks must scroll without laying out
/// every line on every frame. Run the same corpus against both binaries.
#[test]
#[ignore]
fn perf_reading_long_replies() {
    use std::fmt::Write;
    let mut results = Vec::new();
    for kind in ["lines", "outline", "table"] {
        let mut text = String::new();
        if kind == "table" {
            text.push_str("|步骤|原方案|新方案|\n|---|---|---|\n");
        }
        for i in 1..=144 {
            let phrase = CJK[i % CJK.len()];
            match kind {
                "lines" => writeln!(text, "第 {i} 步  {phrase}。{phrase}。"),
                "outline" if i % 9 == 1 => {
                    writeln!(text, "{i:03} h2 第 {} 节 任务与进度", i / 9 + 1)
                }
                "outline" => writeln!(
                    text,
                    "{i:03} p {phrase}。用 `revision` 核对记录，避免重复追加。"
                ),
                _ => writeln!(text, "|{i}|{phrase}|{phrase}。|"),
            }
            .unwrap();
        }
        let mut parse = Vec::new();
        for _ in 0..16 {
            let start = Instant::now();
            let blocks = crate::document::markdown(std::hint::black_box(&text));
            std::hint::black_box(&blocks);
            parse.push(start.elapsed().as_secs_f64() * 1000.);
        }
        let mut bench = Bench::new(
            loaded(&[item(
                1,
                1,
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                },
            )]),
            false,
        );
        let mut first = Vec::new();
        let mut scroll = Samples::default();
        for _ in 0..RUNS {
            bench.reopen();
            first.push(bench.frame().0.as_secs_f64() * 1000.);
            bench.settle(16, None);
            bench.wheel(-36., 16, &mut scroll);
            bench.wheel(36., 16, &mut scroll);
        }
        results.push(json!({"kind":kind,"parse_ms":stats(&parse),"first_ms":stats(&first),
            "scroll":report(&scroll),"frames_ms":scroll.frames,"declared_area":scroll.declared_area}));
    }
    emit("reading_long_replies", json!(results));
}

/// A conversation that runs with nothing new to show: what its moving marks cost in a second. The
/// window sleeps until it asks to be woken, as the real one does.
#[test]
#[ignore]
fn perf_running_marks() {
    let mut app = loaded(&conversation_items(60, "running"));
    let thread = app.product.thread.as_mut().unwrap();
    thread.status = arco_proto::ThreadStatus::Running;
    let thread = thread.clone();
    app.upsert(vec![thread]);
    let mut bench = Bench::new(app, true);
    bench.settle(120, None);
    const SECONDS: u32 = 24;
    // The first turn of a mark prepares its frames.
    for _ in 0..200 {
        bench.sleep();
    }
    let mut samples = Samples::default();
    let start = bench.clock.unwrap();
    while bench.clock.unwrap() - start < Duration::from_secs(SECONDS.into()) {
        let (elapsed, phases) = bench.sleep();
        samples.push(elapsed, phases);
    }
    let seconds = f64::from(SECONDS);
    let busy: f64 = samples.frames.iter().sum();
    emit(
        "running_marks",
        json!({
            "frames_per_second": (samples.frames.len() as f64 / seconds * 10.).round() / 10.,
            "busy_ms_per_second": (busy / seconds * 1000.).round() / 1000.,
            "timing": report(&samples),
        }),
    );
}

/// One answer with two dozen Mermaid flowcharts, against the same fences shown as code. The fast
/// pass scrolls up while the diagrams are still being drawn on their thread; the slow pass lets
/// each one on screen finish; the warm passes scroll over drawn bitmaps.
#[test]
#[ignore]
fn perf_reading_diagrams() {
    use std::fmt::Write;
    let mut results = Vec::new();
    for language in ["text", "mermaid"] {
        let mut text = String::new();
        for i in 0..24 {
            writeln!(
                text,
                "{}\n\n```{language}\nflowchart LR\n  A[请求 {i}] --> B{{检查}}\n  B -->|通过| C[写入索引]\n  B -->|失败| D[重试 {i}]\n  D --> A\n```\n",
                prose(i, 2)
            )
            .unwrap();
        }
        let mut bench = Bench::new(
            loaded(&[item(
                1,
                1,
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                },
            )]),
            false,
        );
        bench.reopen();
        let first = bench.frame().0.as_secs_f64() * 1000.;
        bench.settle(16, None);
        let mut fast = Samples::default();
        bench.wheel(-36., 200, &mut fast);
        let mut slow = Samples::default();
        let mut waits = Vec::new();
        for _ in 0..200 {
            bench.wheel(36., 1, &mut slow);
            let started = Instant::now();
            while crate::diagrams::census().0 > 0 && started.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(1));
                bench.frame();
            }
            waits.push(started.elapsed().as_secs_f64() * 1000.);
        }
        bench.settle(30, None);
        bench.snapshot(&format!("diagrams-{language}"));
        let mut warm = Samples::default();
        for _ in 0..RUNS {
            bench.wheel(-36., 100, &mut warm);
            bench.wheel(36., 100, &mut warm);
        }
        let (pending, bytes) = crate::diagrams::census();
        results.push(json!({
            "language": language, "first_ms": first, "fast": report(&fast), "slow": report(&slow),
            "wait_ms": stats(&waits), "warm": report(&warm), "pending": pending,
            "diagram_mib": bytes as f64 / 1048576.,
        }));
    }
    emit("reading_diagrams", json!(results));
}

fn code(seed: usize, lines: usize) -> String {
    let mut text = String::from("```rust\n");
    for n in 0..lines {
        match n % 4 {
            0 => text.push_str(&format!("fn step_{seed}_{n}(input: &[u8]) -> usize {{\n")),
            1 => text.push_str(&format!(
                "    let total = input.iter().map(|b| *b as usize).sum::<usize>() + {n};\n"
            )),
            2 => text.push_str("    // 汇总后返回结果\n"),
            _ => text.push_str("    total\n}\n"),
        }
    }
    text.push_str("```");
    text
}

fn answer(turn: usize) -> String {
    let lead = prose(turn, 3);
    match turn % 8 {
        0 => format!(
            "{lead}\n\nSee [the guide](https://example.com/guide/{turn}) and run `cargo test -p arco-{turn}` first. {}",
            prose(turn + 1, 2)
        ),
        1 => format!("{lead}\n\n{}\n\n{}", code(turn, 6), prose(turn + 2, 2)),
        2 => format!(
            "{lead}\n\n| Module | Status | Owner | Notes |\n| --- | --- | --- | --- |\n{}\n{}",
            (0..6)
                .map(|row| format!(
                    "| `mod_{turn}_{row}` | {} | 团队 {row} | {} |",
                    if row % 2 == 0 { "passing" } else { "flaky" },
                    LATIN[row % LATIN.len()]
                ))
                .collect::<Vec<_>>()
                .join("\n"),
            prose(turn + 3, 1)
        ),
        3 => format!(
            "{lead}\n\n{}\n\nThe long listing above folds; {}",
            code(turn, 60),
            prose(turn + 4, 1)
        ),
        4 => format!(
            "## Plan for step {turn}\n\n- **First**, {}\n- *Then* check [the log](https://example.com/log/{turn})\n  - nested `detail_{turn}`\n- {}\n- {}\n\n{}",
            prose(turn, 1),
            prose(turn + 1, 1),
            prose(turn + 2, 1),
            prose(turn + 5, 2)
        ),
        5 => format!(
            "{}\n\n$$\\frac{{a_{{{}}}}}{{b + {}}}$$\n\n{}",
            prose(turn + 6, 4),
            turn % 9,
            turn % 5,
            prose(turn + 7, 2)
        ),
        6 => format!(
            "> {}\n\n1. {}\n2. {}\n3. {}\n\n{lead}",
            prose(turn, 1),
            prose(turn + 1, 1),
            prose(turn + 2, 1),
            prose(turn + 3, 1)
        ),
        _ => format!(
            "{lead}\n\n![Diagram {turn}](docs/diagram-{turn}.png)\n\n{}",
            prose(turn + 8, 2)
        ),
    }
}

fn terminal(turn: usize, lines: usize) -> String {
    (0..lines)
        .map(|n| format!("Compiling module_{turn}_{n} v0.{n}.0 · 编译状态 ok"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn item(ordinal: u64, turn: usize, kind: ItemKind) -> Item {
    Item {
        id: format!("perf-{ordinal}"),
        ordinal,
        ts: Some(1_700_000_000_000 + ordinal as i64 * 1000),
        turn_id: Some(format!("turn-{turn}")),
        kind,
    }
}

/// `count` items of a conversation: turns of a user message, sometimes tool calls, an answer
/// in one of eight markdown shapes, and the turn's end. The last answer reads `tail`.
fn conversation_items(count: usize, tail: &str) -> Vec<Item> {
    let icon = STANDARD.encode(include_bytes!("../../desktop/icons/128x128.png"));
    let mut items = Vec::with_capacity(count);
    let mut turn = 0;
    while items.len() < count {
        append_turn(turn, &icon, &mut items);
        turn += 1;
    }
    items.truncate(count);
    let last = items.len() - 1;
    items[last] = item(
        last as u64,
        turn,
        ItemKind::AgentMessage {
            text: format!("{}\n\n{tail}", prose(turn, 2)),
            streaming: false,
        },
    );
    items
}

fn append_turn(turn: usize, icon: &str, items: &mut Vec<arco_proto::Item>) {
    let mut content = vec![ContentBlock::Text {
        text: if turn % 5 == 4 {
            prose(turn + 11, 9)
        } else {
            prose(turn + 11, 1)
        },
    }];
    if turn % 40 == 7 {
        content.push(ContentBlock::Image {
            mime_type: "image/png".into(),
            data: Some(icon.to_owned()),
            uri: None,
        });
    }
    let mut next = |kind| {
        let ordinal = items.len() as u64;
        items.push(item(ordinal, turn, kind));
    };
    next(ItemKind::user(content));
    if turn.is_multiple_of(3) {
        for tool in 0..1 + turn % 2 {
            next(ItemKind::ToolCall(ToolCall {
                call_id: format!("call-{turn}-{tool}"),
                kind: ToolKind::Execute,
                name: Some("shell".into()),
                title: format!("cargo check -p module_{turn}_{tool}"),
                status: ToolStatus::Completed,
                input: None,
                output: None,
                content: vec![ToolContent::Terminal {
                    command: Some(format!("cargo check -p module_{turn}_{tool}")),
                    cwd: None,
                    output: terminal(turn, 24),
                    output_deferred: None,
                    exit_code: Some(0),
                }],
                locations: vec![],
                child_thread_ids: vec![],
            }));
        }
    }
    next(ItemKind::AgentMessage {
        text: answer(turn),
        streaming: false,
    });
    next(ItemKind::TurnEnd {
        stop_reason: StopReason::EndTurn,
        usage: None,
        duration_ms: Some(1200 + turn as u64),
    });
}

struct Page(Conversation);
impl App for Page {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.0.render(ui);
    }
}

fn prefs() -> Value {
    let theme = std::env::var("ARCO_SNAPSHOT_THEME").unwrap_or_else(|_| "light".into());
    json!({"language":"en","theme":theme,"themeId":"default","chatFontSize":14.0})
}

fn summary(id: &str, title: &str) -> ThreadSummary {
    serde_json::from_value(json!({"id":id,"nativeId":id,"agentId":"codex","title":title,"cwd":"C:/fixture/workspace","source":"cli","status":"idle","updatedAt":0,"live":false,"resumable":true,"childCount":0,"archived":false})).unwrap()
}

fn base() -> Conversation {
    let mut conversation = crate::render_tests::conversation_fixture();
    conversation.product.prefs = prefs();
    conversation.product.connected = true;
    let (backend, _) = crate::backend::Backend::recording();
    conversation.backend = Some(backend);
    conversation.timeline = Timeline::default();
    conversation
}

fn loaded(items: &[Item]) -> Conversation {
    let mut conversation = base();
    for item in items {
        conversation.timeline.set(item.clone());
    }
    conversation.snapshot_ready = true;
    conversation
}

struct Bench {
    ctx: Context,
    target: Offscreen,
    page: Page,
    clock: Option<Instant>,
}

#[derive(Default)]
struct Samples {
    frames: Vec<f64>,
    phases: Vec<FrameTimes>,
    declared_area: Vec<f32>,
}
impl Samples {
    fn push(&mut self, elapsed: Duration, phases: FrameTimes) {
        self.frames.push(elapsed.as_secs_f64() * 1000.);
        self.phases.push(phases);
    }
}

fn quantile(values: &[f64], q: f64) -> f64 {
    if values.is_empty() {
        return 0.;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
    sorted[rank - 1]
}

fn stats(values: &[f64]) -> Value {
    let round = |v: f64| (v * 1000.).round() / 1000.;
    json!({
        "n": values.len(),
        "median": round(quantile(values, 0.5)),
        "p95": round(quantile(values, 0.95)),
        "max": round(values.iter().copied().fold(0., f64::max)),
    })
}

fn report(samples: &Samples) -> Value {
    let phase = |pick: fn(&FrameTimes) -> Duration| {
        let values: Vec<f64> = samples
            .phases
            .iter()
            .map(|p| pick(p).as_secs_f64() * 1000.)
            .collect();
        (quantile(&values, 0.5) * 1000.).round() / 1000.
    };
    let passes: Vec<f64> = samples.phases.iter().map(|p| f64::from(p.passes)).collect();
    json!({
        "frame_ms": stats(&samples.frames),
        "phase_median_ms": {
            "build": phase(|p| p.build),
            "layout": phase(|p| p.layout),
            "prepare": phase(|p| p.prepare),
            "draw": phase(|p| p.draw),
        },
        "passes": stats(&passes),
    })
}

impl Bench {
    fn new(conversation: Conversation, motion: bool) -> Self {
        let fonts = assets::fonts(&conversation.product.prefs);
        let target = Offscreen::with_fonts(WIDTH, HEIGHT, SCALE, &fonts).unwrap();
        let theme = if motion {
            Theme::light()
        } else {
            Theme {
                motion: 0.,
                ..Theme::light()
            }
        };
        Self {
            ctx: Context::new(theme),
            target,
            page: Page(conversation),
            clock: Some(Instant::now()),
        }
    }
    fn conversation(&mut self) -> &mut Conversation {
        &mut self.page.0
    }
    /// Shows the conversation afresh at its end, as switching back to it does: a new list
    /// whose rows are measured again, in the same window and text caches.
    fn reopen(&mut self) {
        let conversation = self.conversation();
        conversation.generation += 1;
        conversation.restore = None;
        conversation.bookmarks.clear();
        self.ctx.input.pointer = None;
    }
    fn frame(&mut self) -> (Duration, FrameTimes, FrameOutput) {
        if let Some(clock) = &mut self.clock {
            *clock += FRAME;
        }
        self.ctx.input.time = self.clock;
        let started = Instant::now();
        let output = self.ctx.frame(&mut self.target, &mut self.page);
        (started.elapsed(), self.ctx.frame_times(), output)
    }
    /// One frame, then a sleep until the window asks for the next one.
    fn sleep(&mut self) -> (Duration, FrameTimes) {
        let (elapsed, phases, output) = self.frame();
        if let (false, Some(wake), Some(clock)) = (output.repaint, output.wake, self.clock) {
            self.clock = Some(wake.max(clock + FRAME) - FRAME);
        }
        (elapsed, phases)
    }
    /// Frames until nothing asks for another, at most `limit`.
    fn settle(&mut self, limit: usize, samples: Option<&mut Samples>) -> usize {
        let mut samples = samples;
        for n in 1..=limit {
            let (elapsed, phases, output) = self.frame();
            if let Some(samples) = samples.as_deref_mut() {
                samples.push(elapsed, phases);
            }
            if !output.repaint {
                return n;
            }
        }
        limit
    }
    fn label_visible(&self, text: &str) -> bool {
        self.ctx.accessibility().nodes.iter().any(|(_, node)| {
            (node.value().is_some_and(|value| value.contains(text))
                || node.label().is_some_and(|label| label.contains(text)))
                && node
                    .bounds()
                    .is_some_and(|b| b.y1 > 48. && b.y0 < f64::from(HEIGHT))
        })
    }
    fn chat_center(&self) -> (f32, f32) {
        ((256. + WIDTH) / 2., 300.)
    }
    fn wheel(&mut self, delta: f32, frames: usize, samples: &mut Samples) {
        self.ctx.input.pointer = Some(self.chat_center());
        samples.declared_area.reserve(frames);
        for _ in 0..frames {
            self.ctx.input.scroll = delta;
            self.ctx.input.scroll_notches = true;
            let (elapsed, phases, output) = self.frame();
            samples.declared_area.push(output.damaged);
            samples.push(elapsed, phases);
        }
    }
    fn snapshot(&self, name: &str) {
        let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
            return;
        };
        std::fs::create_dir_all(&directory).unwrap();
        let path = std::path::PathBuf::from(directory).join(format!("perf-{name}.png"));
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
    /// Frames until every attachment in view has decoded, as its worker finishes.
    fn decode_images(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let loading = self.ctx.accessibility().nodes.iter().any(|(_, node)| {
                node.value() == Some(assets::t("common.loading"))
                    || node.label() == Some(assets::t("common.loading"))
            });
            if !loading {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
            self.frame();
        }
        self.settle(60, None);
    }
}

fn sizes() -> Vec<usize> {
    std::env::var("ARCO_PERF_SIZES")
        .ok()
        .map(|sizes| sizes.split(',').filter_map(|s| s.parse().ok()).collect())
        .unwrap_or_else(|| vec![3_000, 30_000])
}

fn emit(name: &str, results: Value) {
    println!(
        "PERF {}",
        json!({"test": name, "window": [1440, 900], "runs": RUNS, "results": results})
    );
}

fn stream_chunks() -> Vec<String> {
    let mut source = String::new();
    for turn in 0..6 {
        source.push_str(&answer(turn * 3 + 1));
        source.push_str("\n\n");
        source.push_str(&answer(turn * 3 + 2));
        source.push_str("\n\n");
    }
    let mut chunks = Vec::new();
    let mut rest = source.as_str();
    while !rest.is_empty() {
        let mut end = rest.len().min(24);
        while !rest.is_char_boundary(end) {
            end += 1;
        }
        chunks.push(rest[..end].to_owned());
        rest = &rest[end..];
    }
    chunks
}

#[path = "conversation_perf_tests/navigation.rs"]
mod navigation;
#[path = "conversation_perf_tests/selection.rs"]
mod selection;
mod wheel;

const WEB_LINKS: &str = "我核对一下你上次做到的矩阵转置练习链接。\n\n- [Google Comprehensive Rust 中文教程](https://google.github.io/comprehensive-rust/zh-CN/)\n- [上次学到的位置：矩阵转置练习](https://google.github.io/comprehensive-rust/zh-CN/tuples-and-arrays/exercise.html)\n- [Rust Playground 在线编译器](https://play.rust-lang.org/)";

#[test]
fn web_link_labels_and_targets_survive_rendering() {
    use cpui::accesskit::Role;
    for dark in [false, true] {
        let mut app = loaded(&[item(
            1,
            1,
            ItemKind::AgentMessage {
                text: format!(
                    "{WEB_LINKS}\n\n也可以在 [Rust 官网](https://www.rust-lang.org/) 阅读文档，或访问 https://play.rust-lang.org/?edition=2024 。"
                ),
                streaming: false,
            },
        )]);
        app.product.thread.as_mut().unwrap().title = "矩阵转置练习".into();
        app.product.prefs["language"] = json!("zh");
        app.product.prefs["sidebarCollapsed"] = json!(true);
        app.product.prefs["theme"] = json!(if dark { "dark" } else { "light" });
        let mut bench = Bench::new(app, false);
        bench.target = Offscreen::with_fonts(
            760.,
            500.,
            SCALE,
            &assets::fonts(&bench.page.0.product.prefs),
        )
        .unwrap();
        bench.settle(16, None);
        let tree = bench.ctx.accessibility();
        let links: Vec<_> = tree
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == Role::Link)
            .collect();
        for label in [
            "Google Comprehensive Rust 中文教程",
            "上次学到的位置：矩阵转置练习",
            "Rust Playground 在线编译器",
            "Rust 官网",
        ] {
            assert!(
                links.iter().any(|(_, n)| n.label() == Some(label)),
                "{label}"
            );
        }
        crate::render_tests::save(
            &bench.target,
            if dark { "links-dark" } else { "links-light" },
        );
        let rect = links
            .iter()
            .find(|(_, n)| n.label() == Some("Rust Playground 在线编译器"))
            .unwrap()
            .1
            .bounds()
            .unwrap();
        bench.ctx.input.pointer = Some((
            (rect.x0 + rect.x1) as f32 / 2.,
            (rect.y0 + rect.y1) as f32 / 2.,
        ));
        bench.settle(16, None);
        if !dark {
            crate::render_tests::save(&bench.target, "links-hover");
        }
        // The icon uses the link's original hit target, with no extra label.
        bench.ctx.input.pointer = Some((rect.x0 as f32 + 5., (rect.y0 + rect.y1) as f32 / 2.));
        bench.ctx.input.secondary = true;
        bench.frame();
        bench.settle(10, None);
        assert!(
            bench
                .ctx
                .accessibility()
                .nodes
                .iter()
                .any(|(_, node)| node.role() == Role::MenuItemCheckBox)
        );
        assert!(bench.label_visible("play.rust-lang.org"));
    }
}

#[test]
#[ignore = "manual web-link scrolling benchmark"]
fn perf_web_link_scroll() {
    let items = (1..=120)
        .map(|n| {
            item(
                n,
                n as usize,
                ItemKind::AgentMessage {
                    text: WEB_LINKS.to_owned(),
                    streaming: false,
                },
            )
        })
        .collect::<Vec<_>>();
    let mut bench = Bench::new(loaded(&items), false);
    bench.settle(16, None);
    let mut samples = Samples::default();
    for _ in 0..3 {
        bench.wheel(-36., 32, &mut samples);
        bench.wheel(36., 32, &mut samples);
    }
    println!(
        "PERF {}",
        json!({"test":"web_links","window":[1440,900],"runs":3,"results":report(&samples)})
    );
}
