//! Windows diagnostic. Compare identical recordings on the same hardware.
//! No screenshots, accessibility queries or logging in the measured loop.
use super::*;

#[test]
fn new_rows_use_the_column_width_and_correct_a_bad_estimate_before_paint() {
    #[derive(Default)]
    struct Rows {
        key: u32,
        estimate: f32,
        widths: Vec<f32>,
    }
    impl cpui::App for Rows {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            ui.with_width_estimate(self.estimate, |ui| {
                ui.key(self.key, |ui| {
                    ui.column().w(210).h(32).children(|ui| {
                        self.widths.push(ui.available_width());
                    });
                });
            });
        }
    }
    let mut d = crate::test_driver::Driver::new(Rows::default());
    for (key, estimate, expected) in [
        (1, 210., &[210.][..]),
        (2, 180., &[180., 210.]),
        (2, 190., &[210.]),
    ] {
        d.app.key = key;
        d.app.estimate = estimate;
        d.app.widths.clear();
        d.frame();
        assert_eq!(d.app.widths, expected);
    }
}

#[test]
fn scroll_extent_roundoff_skips_only_the_redundant_layout_pass() {
    struct View {
        passes: usize,
        after_measure: f32,
    }
    impl cpui::App for View {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.passes += 1;
            let extent = if self.passes == 1 {
                10_512.183
            } else {
                self.after_measure
            };
            ui.scroll().w_fill().h(300).children(|ui| {
                ui.column().w_fill().h(extent).children(|_| {});
            });
        }
    }
    let passes = |after_measure| {
        crate::test_driver::Driver::new(View {
            passes: 0,
            after_measure,
        })
        .app
        .passes
    };
    let unchanged = passes(10_512.183);
    assert_eq!(unchanged, 2);
    assert_eq!(passes(10_512.183_f32.next_up()), unchanged);
    assert!(passes(10_513.) > unchanged);
    assert!(passes(299.) > unchanged);
}

fn tail_y(bench: &Bench) -> f64 {
    bench
        .ctx
        .accessibility()
        .nodes
        .iter()
        .find_map(|(_, node)| {
            (node.value() == Some("wheel row 99")).then(|| node.bounds().unwrap().y0)
        })
        .expect("last visible message")
}

#[test]
fn timestamped_wheel_moves_the_body_on_the_first_draw_only_inside_the_viewport() {
    let items = (0..100)
        .map(|i| {
            item(
                i,
                1,
                ItemKind::AgentMessage {
                    text: format!("wheel row {i}"),
                    streaming: false,
                },
            )
        })
        .collect::<Vec<_>>();
    let mut bench = Bench::new(loaded(&items), true);
    for delta in [60., 180.] {
        bench.reopen();
        bench.settle(30, None);
        let initial = tail_y(&bench);
        for point in [
            None,
            Some((40., 150.)),
            Some((500., 22.)),
            Some((500., HEIGHT - 42.)),
        ] {
            notch(&mut bench, point, -delta);
            assert_eq!(tail_y(&bench), initial, "{point:?}");
        }
        let point = Some(bench.chat_center());
        let first = notch(&mut bench, point, -delta);
        assert!(
            first.drawn && tail_y(&bench) > initial,
            "first wheel {delta}"
        );
        bench.settle(60, None);
        assert!(!bench.label_visible("wheel row 99") || tail_y(&bench) > initial);
        notch(&mut bench, point, delta);
        bench.settle(60, None);
        assert!((tail_y(&bench) - initial).abs() <= 1.);
    }
}

fn notch(bench: &mut Bench, point: Option<(f32, f32)>, delta: f32) -> FrameOutput {
    bench.ctx.input.pointer = point;
    bench.ctx.input.scroll = delta;
    bench.ctx.input.scroll_notches = true;
    bench.ctx.input.scroll_at = bench.clock.map(|now| now + FRAME);
    bench.frame().2
}

fn thread_cycles() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(handle: isize, cycles: *mut u64) -> i32;
    }
    let mut cycles = 0;
    // SAFETY: -2 is the current thread pseudo-handle. The output is writable.
    assert_ne!(unsafe { QueryThreadCycleTime(-2, &mut cycles) }, 0);
    cycles
}

fn record(bench: &mut Bench, step: f32) -> Value {
    const STEPS: usize = 120;
    bench.reopen();
    bench.settle(30, None);
    bench.ctx.input.pointer = Some(bench.chat_center());
    bench.settle(30, None);
    let mut samples = Samples::default();
    samples.frames.reserve(2 * STEPS + 60);
    samples.phases.reserve(2 * STEPS + 60);
    let mut damage = 0.;
    let mut first = Vec::with_capacity(2);
    let start = thread_cycles();
    for delta in [-step, step] {
        for index in 0..STEPS {
            bench.ctx.input.scroll = delta;
            bench.ctx.input.scroll_notches = true;
            bench.ctx.input.scroll_at = bench.clock.map(|now| now + FRAME);
            let (elapsed, phases, output) = bench.frame();
            if index == 0 {
                first.push(elapsed.as_micros());
            }
            damage += output.damaged;
            samples.push(elapsed, phases);
        }
        bench.settle(30, Some(&mut samples));
    }
    let cycles = thread_cycles() - start;
    json!({
        "step": step, "input_count": STEPS * 2, "cycles": cycles,
        "first_us": first, "damage_per_input": damage / (2 * STEPS) as f32,
        "sum_ms": samples.frames.iter().sum::<f64>(), "timing": report(&samples),
    })
}

#[test]
#[ignore = "release wheel timings on an isolated offscreen window"]
fn perf_scroll_cost() {
    let items = conversation_items(3_000, "wheel-end");
    let mut bench = Bench::new(loaded(&items), true);
    bench.settle(30, None);
    bench.decode_images();
    let mut output = Vec::new();
    let compare_rail = std::env::var_os("ARCO_PERF_COMPARE_RAIL").is_some();
    for step in [60., 180.] {
        output.push(record(&mut bench, step));
    }
    if compare_rail {
        let rail = std::mem::take(&mut bench.conversation().timeline.rail);
        let without = record(&mut bench, 180.);
        bench.conversation().timeline.rail = rail;
        output.push(json!({"without_rail": without}));
    }
    println!("WHEEL {}", json!(output));
}

#[test]
#[ignore = "release wheel timings across large folded turns with file changes"]
fn perf_scroll_changes() {
    let mut items = Vec::new();
    for turn in 0..32 {
        let mut push = |kind| items.push(item(items.len() as u64, turn, kind));
        push(ItemKind::user(vec![ContentBlock::Text {
            text: prose(turn, 1),
        }]));
        for n in 0..100 {
            let path = format!("src/module_{turn}/file_{}.rs", n % 24);
            push(ItemKind::ToolCall(ToolCall {
                call_id: format!("edit-{turn}-{n}"),
                kind: ToolKind::Edit,
                name: None,
                title: path.clone(),
                status: ToolStatus::Completed,
                input: None,
                output: None,
                content: vec![arco_proto::ToolContent::Diff {
                    path,
                    old_text: Some("old".into()),
                    new_text: Some("new".into()),
                    unified: None,
                }],
                locations: vec![],
                child_thread_ids: vec![],
            }));
        }
        push(ItemKind::AgentMessage {
            text: prose(turn, 3),
            streaming: false,
        });
        push(ItemKind::TurnEnd {
            stop_reason: StopReason::EndTurn,
            usage: None,
            duration_ms: Some(3000),
        });
    }
    let mut bench = Bench::new(loaded(&items), true);
    bench.settle(30, None);
    assert!(bench.label_visible("24 files changed"));
    bench.snapshot("scroll-changes");
    let samples = [60., 180.].map(|step| record(&mut bench, step));
    println!("CHANGES {}", json!(samples));
}
