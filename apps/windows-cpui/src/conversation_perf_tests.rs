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
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const WIDTH: f32 = 1152.;
const HEIGHT: f32 = 720.;
const SCALE: f32 = 1.25;
const FRAME: Duration = Duration::from_micros(16_667);
const RUNS: usize = 5;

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
        results.push(json!({"kind":kind,"parse_ms":stats(&parse),"first_ms":stats(&first),"scroll":report(&scroll)}));
    }
    emit("reading_long_replies", json!(results));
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
    let icon = STANDARD.encode(include_bytes!("../../desktop/src-tauri/icons/128x128.png"));
    let mut items = Vec::with_capacity(count);
    let mut turn = 0;
    while items.len() < count {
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
                data: Some(icon.clone()),
                uri: None,
            });
        }
        let mut next = |kind| {
            let ordinal = items.len() as u64;
            items.push(item(ordinal, turn, kind));
        };
        next(ItemKind::UserMessage { content });
        if turn % 3 == 0 {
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
        conversation.pinned = None;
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
        for _ in 0..frames {
            self.ctx.input.scroll = delta;
            self.ctx.input.scroll_notches = true;
            let (elapsed, phases, _) = self.frame();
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

/// Opening a conversation from the sidebar, as the app does: its newest page of 50 items
/// arrives, is prepared off the UI thread and applied, then the tail is laid out and drawn.
/// Switching back to a conversation still in the hot cache restores it without a read.
#[test]
#[ignore]
fn perf_open_and_switch() {
    let mut results = Vec::new();
    for size in sizes() {
        let a = conversation_items(size, "tail-marker-a");
        let b = conversation_items(size, "tail-marker-b");
        let mut conversation = base();
        let (ida, idb) = ("codex:perf-a", "codex:perf-b");
        conversation.upsert(vec![summary(ida, "Perf A"), summary(idb, "Perf B")]);
        conversation.selected = String::new();
        conversation.product.thread = None;
        let mut bench = Bench::new(conversation, true);
        bench.clock = None;
        bench.settle(10, None);
        let (mut cold, mut cold_frames, mut hot, mut hot_frames) =
            (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        let mut samples = Samples::default();
        for run in 0..RUNS * 2 {
            let (id, items, tail) = if run % 2 == 0 {
                (ida, &a, "tail-marker-a")
            } else {
                (idb, &b, "tail-marker-b")
            };
            // The first visit to each reads it; later ones restore it from the hot cache, until
            // the cache is cleared every other round to read again.
            if run % 4 == 0 {
                bench.conversation().recent.clear();
            }
            let woke = Arc::new(AtomicBool::new(false));
            let waker = {
                let woke = woke.clone();
                cpui::Waker::new(move || woke.store(true, Ordering::Release))
            };
            let started = Instant::now();
            let mut excluded = Duration::ZERO;
            bench.conversation().open(id.into());
            let cached = !bench.conversation().opening;
            if !cached {
                let generation = bench.conversation().generation;
                let page = ThreadOpenResult {
                    thread: summary(id, if id == ida { "Perf A" } else { "Perf B" }),
                    items: items[items.len() - 50..].to_vec(),
                    has_more: true,
                    seq: 0,
                    options: vec![],
                    commands: vec![],
                    usage: Default::default(),
                    queue: vec![],
                };
                bench
                    .conversation()
                    .update_model(Update::opened(generation, page));
            }
            let mut frames = 0;
            loop {
                let delay = bench.conversation().poll_history(waker.clone());
                let (elapsed, phases, output) = bench.frame();
                samples.push(elapsed, phases);
                frames += 1;
                let check = Instant::now();
                let done = !bench.conversation().opening
                    && !bench
                        .conversation()
                        .history
                        .active(history_load::Lane::Main)
                    && bench.label_visible(tail);
                excluded += check.elapsed();
                if done || frames > 600 {
                    break;
                }
                // The app sleeps until the next due time or the worker's wake; while it waits
                // for the worker, an animation on screen is drawn once per display frame.
                let waiting = bench
                    .conversation()
                    .history
                    .active(history_load::Lane::Main);
                let wait = match delay {
                    Some(delay) => Some(delay),
                    None if waiting && output.repaint => Some(FRAME),
                    None if waiting => Some(Duration::from_secs(1)),
                    None => None,
                };
                if let Some(wait) = wait {
                    let until = Instant::now() + wait;
                    while Instant::now() < until && !woke.swap(false, Ordering::AcqRel) {
                        std::thread::sleep(Duration::from_micros(200));
                    }
                }
            }
            let total = (started.elapsed() - excluded).as_secs_f64() * 1000.;
            if cached {
                hot.push(total);
                hot_frames.push(frames as f64);
            } else {
                cold.push(total);
                cold_frames.push(frames as f64);
            }
            bench.settle(30, None);
        }
        results.push(json!({
            "messages": size,
            "cold_open_ms": stats(&cold),
            "cold_open_frames": stats(&cold_frames),
            "hot_switch_ms": stats(&hot),
            "hot_switch_frames": stats(&hot_frames),
            "frames": report(&samples),
        }));
    }
    emit("open_and_switch", json!(results));
}

/// Opening a conversation whose whole history is already in memory, as after reading it back to
/// the start: the first frame lays out the tail of every one of its rows.
#[test]
#[ignore]
fn perf_open_loaded() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-loaded");
        let mut times = Vec::new();
        let mut frames = Vec::new();
        let mut samples = Samples::default();
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            let started = Instant::now();
            let mut excluded = Duration::ZERO;
            let mut count = 0;
            loop {
                let (elapsed, phases, output) = bench.frame();
                samples.push(elapsed, phases);
                count += 1;
                let check = Instant::now();
                let done = !output.repaint && bench.label_visible("tail-marker-loaded");
                excluded += check.elapsed();
                if done || count > 120 {
                    break;
                }
            }
            times.push((started.elapsed() - excluded).as_secs_f64() * 1000.);
            frames.push(count as f64);
        }
        results.push(json!({
            "messages": size,
            "open_ms": stats(&times),
            "open_frames": stats(&frames),
            "frames": report(&samples),
        }));
    }
    emit("open_loaded", json!(results));
}

/// The wheel turned a notch every frame for 200 frames up through history and 200 back down.
#[test]
#[ignore]
fn perf_wheel_scroll() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-wheel");
        let (mut up, mut down) = (Samples::default(), Samples::default());
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            bench.wheel(-60., 200, &mut up);
            bench.wheel(60., 200, &mut down);
        }
        results.push(json!({
            "messages": size,
            "up": report(&up),
            "down": report(&down),
        }));
    }
    emit("wheel_scroll", json!(results));
}

/// A page up at a time, 20 times, then 20 pages down; then a jump far back through the rail and
/// the jump to the latest message. Each counts the frames until the view is still.
#[test]
#[ignore]
fn perf_page_and_jump() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-page");
        let mut page = Samples::default();
        let (mut page_ms, mut page_frames) = (Vec::new(), Vec::new());
        let (mut far_ms, mut far_frames) = (Vec::new(), Vec::new());
        let (mut latest_ms, mut latest_frames) = (Vec::new(), Vec::new());
        let label = assets::text(&prefs(), "thread.jumpLatest");
        let mut bench = Bench::new(loaded(&items), true);
        for _ in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            bench.ctx.input.pointer = Some(bench.chat_center());
            for step in 0..40 {
                let sign = if step < 20 { -1. } else { 1. };
                bench.ctx.input.scroll = sign * HEIGHT * 0.875;
                bench.ctx.input.scroll_notches = false;
                let started = Instant::now();
                let frames = bench.settle(120, Some(&mut page));
                page_ms.push(started.elapsed().as_secs_f64() * 1000.);
                page_frames.push(frames as f64);
            }
            let ordinal = items[items.len() / 2].ordinal;
            bench.conversation().restore = Some((ordinal, 0, 0.));
            let started = Instant::now();
            let frames = bench.settle(120, None);
            far_ms.push(started.elapsed().as_secs_f64() * 1000.);
            far_frames.push(frames as f64);
            let jump = bench
                .ctx
                .accessibility()
                .nodes
                .iter()
                .find(|(_, n)| {
                    n.role() == cpui::accesskit::Role::Button && n.label() == Some(label.as_str())
                })
                .and_then(|(_, n)| n.bounds())
                .expect("jump to latest");
            let at = (
                ((jump.x0 + jump.x1) / 2.) as f32,
                ((jump.y0 + jump.y1) / 2.) as f32,
            );
            bench.ctx.input.pointer = Some(at);
            (bench.ctx.input.pressed, bench.ctx.input.down) = (true, true);
            bench.frame();
            let started = Instant::now();
            (bench.ctx.input.released, bench.ctx.input.down) = (true, false);
            let frames = bench.settle(120, None);
            latest_ms.push(started.elapsed().as_secs_f64() * 1000.);
            latest_frames.push(frames as f64);
            assert!(bench.label_visible("tail-marker-page"));
        }
        results.push(json!({
            "messages": size,
            "page_ms": stats(&page_ms),
            "page_frames": stats(&page_frames),
            "page": report(&page),
            "far_jump_ms": stats(&far_ms),
            "far_jump_frames": stats(&far_frames),
            "jump_latest_ms": stats(&latest_ms),
            "jump_latest_frames": stats(&latest_frames),
        }));
    }
    emit("page_and_jump", json!(results));
}

/// An answer streaming at the end: 200 frames, each adding a chunk of mixed prose, code and a
/// table, while the view follows it.
#[test]
#[ignore]
fn perf_streaming() {
    let mut results = Vec::new();
    for size in sizes() {
        let items = conversation_items(size, "tail-marker-stream");
        let mut samples = Samples::default();
        let mut bench = Bench::new(loaded(&items), true);
        for run in 0..RUNS {
            bench.reopen();
            bench.settle(30, None);
            let ordinal = (items.len() + run) as u64;
            let id = format!("perf-{ordinal}");
            bench.conversation().timeline.set(item(
                ordinal,
                usize::MAX / 2,
                ItemKind::AgentMessage {
                    text: String::new(),
                    streaming: true,
                },
            ));
            bench.settle(5, None);
            let mut text = String::new();
            for chunk in stream_chunks().iter().take(200) {
                bench.conversation().timeline.delta(&id, chunk);
                text.push_str(chunk);
                let (elapsed, phases, _) = bench.frame();
                samples.push(elapsed, phases);
            }
            bench.conversation().timeline.set(item(
                ordinal,
                usize::MAX / 2,
                ItemKind::AgentMessage {
                    text,
                    streaming: false,
                },
            ));
        }
        results.push(json!({"messages": size, "stream": report(&samples)}));
    }
    emit("streaming", json!(results));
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

/// The frames the optimizations must leave identical: the tail, wheel positions up through the
/// history and back, the middle of a glide, page steps, a rail jump, the jump back, an opened
/// conversation and a finished stream. Deterministic: the frame clock is fixed.
#[test]
#[ignore]
fn perf_snapshots() {
    let size = sizes().into_iter().min().unwrap_or(3_000);
    let items = conversation_items(size, "tail-marker-snap");
    let mut bench = Bench::new(loaded(&items), true);
    bench.settle(30, None);
    bench.decode_images();
    bench.snapshot("tail");
    let mut ignored = Samples::default();
    for (step, frames) in [(1, 7), (2, 40), (3, 80), (4, 120)] {
        bench.wheel(-60., frames, &mut ignored);
        bench.snapshot(&format!("wheel-up-{step}-glide"));
        bench.settle(60, None);
        bench.decode_images();
        bench.snapshot(&format!("wheel-up-{step}"));
    }
    bench.wheel(60., 90, &mut ignored);
    bench.settle(60, None);
    bench.decode_images();
    bench.snapshot("wheel-down");
    bench.ctx.input.pointer = Some(bench.chat_center());
    for step in 0..6 {
        bench.ctx.input.scroll = -HEIGHT * 0.875;
        bench.ctx.input.scroll_notches = false;
        bench.settle(120, None);
        if step % 2 == 1 {
            bench.decode_images();
            bench.snapshot(&format!("page-up-{step}"));
        }
    }
    let ordinal = items[items.len() / 3].ordinal;
    bench.conversation().restore = Some((ordinal, 0, 0.));
    bench.settle(120, None);
    bench.decode_images();
    bench.snapshot("rail-jump");
    bench.wheel(-60., 30, &mut ignored);
    bench.settle(60, None);
    bench.decode_images();
    bench.snapshot("rail-jump-wheel");
    let label = assets::text(&prefs(), "thread.jumpLatest");
    let jump = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find(|(_, n)| {
            n.role() == cpui::accesskit::Role::Button && n.label() == Some(label.as_str())
        })
        .and_then(|(_, n)| n.bounds())
        .expect("jump to latest");
    bench.ctx.input.pointer = Some((
        ((jump.x0 + jump.x1) / 2.) as f32,
        ((jump.y0 + jump.y1) / 2.) as f32,
    ));
    (bench.ctx.input.pressed, bench.ctx.input.down) = (true, true);
    bench.frame();
    (bench.ctx.input.released, bench.ctx.input.down) = (true, false);
    bench.settle(120, None);
    bench.ctx.input.pointer = Some(bench.chat_center());
    bench.settle(30, None);
    bench.snapshot("jump-latest");
    let ordinal = items.len() as u64;
    let id = format!("perf-{ordinal}");
    bench.conversation().timeline.set(item(
        ordinal,
        usize::MAX / 2,
        ItemKind::AgentMessage {
            text: String::new(),
            streaming: true,
        },
    ));
    let chunks = stream_chunks();
    let mut text = String::new();
    for chunk in chunks.iter().take(160) {
        bench.conversation().timeline.delta(&id, chunk);
        text.push_str(chunk);
        bench.frame();
    }
    bench.conversation().timeline.set(item(
        ordinal,
        usize::MAX / 2,
        ItemKind::AgentMessage {
            text,
            streaming: false,
        },
    ));
    bench.conversation().arrivals.clear();
    bench.settle(60, None);
    bench.snapshot("stream-finished");
    for (name, motion) in [("open", true), ("open-still", false)] {
        let mut bench = Bench::new(loaded(&items[items.len() - 50..]), motion);
        bench.settle(30, None);
        bench.decode_images();
        bench.snapshot(name);
    }
}

fn select_answer() -> (Bench, cpui::accesskit::Rect) {
    let items = conversation_items(40, "tail-marker-selection");
    let mut bench = Bench::new(loaded(&items), false);
    bench.settle(30, None);
    let lines: Vec<(f32, f32, f32)> = bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .filter(|(_, n)| {
            n.value()
                .is_some_and(|v| LATIN.iter().chain(&CJK).any(|s| v.contains(s)))
        })
        .filter_map(|(_, n)| n.bounds())
        .filter(|b| b.y0 > 60. && b.y1 < f64::from(HEIGHT) - 160. && b.width() > 200.)
        .map(|b| (b.x0 as f32, b.y0 as f32, b.y1 as f32))
        .collect();
    let dialog = |bench: &Bench| {
        bench
            .ctx
            .accessibility()
            .nodes
            .iter()
            .find(|(_, n)| n.role() == cpui::accesskit::Role::Dialog)
            .and_then(|(_, n)| n.bounds())
    };
    let mut shown = None;
    for (x, top, _) in lines.into_iter().take(8) {
        let y = top + 8.;
        bench.ctx.input.pointer = Some((x + 4., y));
        bench.ctx.input.pressed = true;
        bench.ctx.input.down = true;
        bench.frame();
        bench.ctx.input.pressed = false;
        for step in 1..=6 {
            bench.ctx.input.pointer = Some((x + 4. + step as f32 * 30., y));
            bench.frame();
        }
        bench.ctx.input.down = false;
        bench.ctx.input.released = true;
        bench.frame();
        bench.ctx.input.released = false;
        bench.settle(30, None);
        if let Some(bounds) = dialog(&bench) {
            shown = Some(bounds);
            break;
        }
    }
    let bounds = shown.expect("selecting answer text shows its actions");
    (bench, bounds)
}

#[test]
fn selection_actions_follow_cancellation_and_still_accept_clicks() {
    fn click(bench: &mut Bench, x: f32, y: f32) {
        bench.ctx.input.pointer = Some((x, y));
        bench.frame();
        bench.ctx.input.pressed = true;
        bench.ctx.input.down = true;
        bench.frame();
        bench.ctx.input.pressed = false;
        bench.frame();
        bench.ctx.input.down = false;
        bench.ctx.input.released = true;
        bench.frame();
        bench.ctx.input.released = false;
        bench.settle(12, None);
    }
    for event in ["click", "escape", "scroll", "switch", "quote", "reply"] {
        let (mut bench, bounds) = select_answer();
        let x = (bounds.x0 + bounds.width() * 0.5) as f32;
        let y = (bounds.y0 + bounds.height() * 0.5) as f32;
        match event {
            "click" => click(&mut bench, x, y + 32.),
            "escape" => bench.ctx.input.keys.push(cpui::Key::Escape),
            "scroll" => bench.ctx.input.scroll = 60.,
            "switch" => bench.reopen(),
            "quote" => click(&mut bench, x - bounds.width() as f32 / 4., y),
            "reply" => click(&mut bench, x + bounds.width() as f32 / 4., y),
            _ => unreachable!(),
        }
        bench.frame();
        bench.ctx.input.scroll = 0.;
        bench.settle(12, None);
        let app = bench.conversation();
        assert_eq!(app.product.reply_open, event == "reply", "{event}");
        assert_eq!(
            app.drafts
                .get(&app.selected)
                .is_some_and(|d| d.starts_with("> ")),
            event == "quote",
            "{event}"
        );
        if event != "reply" {
            assert!(
                !bench
                    .ctx
                    .accessibility()
                    .nodes
                    .iter()
                    .any(|(_, n)| n.role() == cpui::accesskit::Role::Dialog),
                "{event}"
            );
        }
    }
}

/// Selecting part of an answer shows the quote and reply actions in a popover as narrow as its
/// two buttons, as in the original; with `ARCO_SNAPSHOT_DIR` it writes the frame.
#[test]
#[ignore]
fn snapshot_selection_actions() {
    let (bench, bounds) = select_answer();
    bench.snapshot("selection-actions");
    println!(
        "selection actions {:.0}x{:.0}",
        bounds.width(),
        bounds.height()
    );
    assert!(
        (90.0..170.0).contains(&bounds.width()),
        "{}",
        bounds.width()
    );
    assert!(
        (30.0..40.0).contains(&bounds.height()),
        "{}",
        bounds.height()
    );
}

#[test]
fn answered_questions_render_as_readable_history() {
    let question = "这套工具支持 Windows、macOS 和 Linux。你希望如何安装？";
    let answer = "先预演迁移，再共享个人技能，保留各端特例。";
    let data = serde_json::json!([{
        "questionItemId": r#"["request_user_input_async","call_history",0]"#,
        "question":question, "answer":answer
    }]);
    let envelope =
        format!("<send_user_message_question_reply>\n{data}\n</send_user_message_question_reply>");
    let message = item(
        1,
        1,
        ItemKind::UserMessage {
            content: vec![ContentBlock::Text {
                text: envelope.clone(),
            }],
        },
    );
    let reply = item(2, 1, ItemKind::AgentMessage {
        text: "已完成优化。**Codex、Claude Code、agy 现在共用一套个人技能库**，三个客户端均已识别全部 91 个技能。\n\n**一、提示词优化效果**\n\n| 优化对象 | 优化前 | 优化后 | 降幅 |\n| --- | ---: | ---: | ---: |\n| 91 个个人技能描述 | 7,334 | 1,528 | 79% |\n| 91 个个人技能入口 | 223,357 | 93,068 | 58% |\n| 36 个工程仓库技能入口 | 77,462 | 20,313 | 74% |\n| Codex 全局提示词 | 1,288 | 626 | 51% |\n\n迁移完成后，仍可在各客户端单独配置例外。".into(),streaming:false
    });
    for (width, dark, name) in [
        (1152., false, "chat-light"),
        (1152., true, "chat-dark"),
        (390., false, "chat-narrow"),
    ] {
        let mut app = loaded(&[message.clone(), reply.clone()]);
        app.product.prefs = json!({"language":"zh","theme":if dark{"dark"}else{"light"},"chatFontSize":14.0,"sidebarCollapsed":width < 680.});
        let mut bench = Bench::new(app, false);
        bench.ctx = Context::new(Theme {
            motion: 0.,
            ..if dark { Theme::dark() } else { Theme::light() }
        });
        bench.target = Offscreen::with_fonts(
            width,
            930.,
            SCALE,
            &assets::fonts(&bench.page.0.product.prefs),
        )
        .unwrap();
        if width < 680. {
            // A narrow conversation is a pane in a split, not a full desktop window.
            struct Pane(Conversation);
            impl App for Pane {
                fn ui(&mut self, ui: &mut Ui<'_>) {
                    assets::set_current(&self.0.product.prefs, ui.theme().is_dark());
                    ui.column().fill().children(|ui| self.0.conversation(ui));
                }
            }
            let mut pane = Pane(std::mem::take(&mut bench.page.0));
            for _ in 0..8 {
                bench.ctx.frame(&mut bench.target, &mut pane);
            }
            bench.page.0 = pane.0;
        } else {
            bench.settle(24, None);
        }
        bench.snapshot(name);
        let nodes = bench.ctx.accessibility().nodes;
        for label in [question, answer] {
            let node = nodes
                .iter()
                .find(|(_, n)| n.value() == Some(label))
                .expect("visible question and response");
            let bounds = node.1.bounds().unwrap();
            assert!(
                bounds.x0 >= 0. && bounds.x1 <= f64::from(width) + 1.,
                "{bounds:?}"
            );
        }
        assert!(
            !nodes
                .iter()
                .any(|(_, n)| n.value().is_some_and(|s| s.contains("questionItemId")))
        );
    }
    assert_eq!(
        user_message::copy_text(&envelope),
        format!("{question}\n{answer}")
    );
    for text in [
        format!("example {envelope}"),
        envelope.replace("call_history", ""),
        envelope.replace("request_user_input_async", "other"),
        envelope.replace("questionItemId", "unknown"),
        envelope.replace("[{", "[null,{"),
    ] {
        assert!(user_message::answers(&text).is_none());
        assert_eq!(user_message::copy_text(&text), text);
    }
}
