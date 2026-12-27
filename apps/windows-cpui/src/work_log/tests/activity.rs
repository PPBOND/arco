use crate::{
    assets, inline_images::Images, math::Math, reasoning::Thought, test_driver::Driver, work_log,
    work_projection::Totals,
};
use cpui::{App, Context, Offscreen, Ui};
use std::time::{Duration, Instant};

#[test]
fn a_cached_summary_does_not_look_up_tool_names_again() {
    struct Group {
        revision: u64,
        lookups: std::cell::Cell<usize>,
    }
    impl App for Group {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let stats = Totals {
                items: 2,
                read: 1,
                thoughts: 1,
                ..Default::default()
            };
            work_log::group(ui, false, false, stats, self.revision, |_| {
                self.lookups.set(self.lookups.get() + 1);
                Some("Read file".to_owned())
            });
        }
    }
    let mut d = Driver::new(Group {
        revision: 1,
        lookups: Default::default(),
    });
    d.frame();
    assert_eq!(d.app.lookups.get(), 1);
    d.app.revision += 1;
    d.frame();
    assert_eq!(d.app.lookups.get(), 2);
}

struct Activity {
    thought: Thought,
    math: Math,
    images: Images,
    waiting: bool,
    since: Instant,
}

impl App for Activity {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.column().fill().p(24).gap(0).children(|ui| {
            let summaries = [
                (
                    Totals {
                        items: 4,
                        ..Default::default()
                    },
                    "我会先核对原文，再把关键图表整理到文档里。",
                ),
                (
                    Totals {
                        items: 20,
                        commands: 3,
                        web: 1,
                        failed: 2,
                        ..Default::default()
                    },
                    "已找到原始数据，正在比对图表中的标注。",
                ),
                (
                    Totals {
                        items: 43,
                        read: 8,
                        commands: 4,
                        ..Default::default()
                    },
                    "图 5 到图 7 的趋势一致，接下来检查坐标和单位。",
                ),
            ];
            for (stats, text) in summaries {
                work_log::group(ui, false, false, stats, 0, |_| None);
                ui.text(text).w_fill().text_size(14.).line_height(23.);
            }
            work_log::group(
                ui,
                false,
                true,
                Totals {
                    items: 13,
                    ..Default::default()
                },
                0,
                |_| None,
            );
            if self.waiting {
                let now = work_log::Now {
                    text: "正在运行 cargo test".into(),
                    detail: String::new(),
                    step: Some(1),
                };
                work_log::working(ui, -20., self.since, &now);
            } else {
                self.thought.show(
                    ui,
                    &mut self.math,
                    &mut self.images,
                    "",
                    (crate::timeline_view::main_document("test"), 1),
                    crate::reasoning::Place {
                        current: true,
                        step: false,
                    },
                );
            }
        });
    }
}

fn scene(width: f32, dark: bool) -> Driver<Activity> {
    let prefs = serde_json::json!({"language":"zh","themeId":"default","theme":if dark {"dark"}else{"light"}});
    assets::set_current(&prefs, dark);
    Driver {
        r: Offscreen::with_fonts(width, 540., 1.25, &assets::fonts(&prefs)).unwrap(),
        ctx: Context::new(assets::theme(&prefs, dark)),
        app: Activity {
            thought: Thought::new("**核对图表与原始数据**\n\n先按时间对齐两组样本，再检查采样间隔。\n\n- 统一时间单位\n- 复核峰值和异常点".into(), true, None),
            math: Default::default(),
            images: Default::default(),
            waiting: false,
            since: Instant::now() - Duration::from_secs(12),
        },
    }
}

#[test]
fn running_ring_animates_without_moving_the_label_or_waking_after_completion() {
    struct Waiting(Option<Instant>);
    impl App for Waiting {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            if let Some(since) = self.0 {
                let now = work_log::Now {
                    text: "处理中".into(),
                    detail: String::new(),
                    step: None,
                };
                work_log::working(ui, 0., since, &now);
            }
        }
    }
    for dark in [false, true] {
        let prefs = serde_json::json!({"language":"zh","themeId":"default","theme":if dark {"dark"}else{"light"}});
        assets::set_current(&prefs, dark);
        let mut d = Driver {
            ctx: Context::new(assets::theme(&prefs, dark)),
            r: Offscreen::with_fonts(165., 40., 2., &assets::fonts(&prefs)).unwrap(),
            app: Waiting(Some(Instant::now() - Duration::from_secs(20))),
        };
        let start = Instant::now();
        let mut frames = Vec::new();
        let mut bounds = None;
        for step in 0..3 {
            d.ctx.input.time = Some(start + Duration::from_millis(step * 500));
            let output = d.frame();
            assert!(!output.repaint && output.wake.is_some());
            let label = d
                .nodes()
                .into_iter()
                .find_map(|(_, node)| {
                    (node.value() == Some("处理中")).then(|| node.bounds().unwrap())
                })
                .unwrap();
            assert_eq!(bounds.get_or_insert(label), &label);
            frames.push(d.r.snapshot().pixels.to_vec());
            if step == 1 {
                crate::render_tests::save(
                    &d.r,
                    if dark {
                        "working-dark"
                    } else {
                        "working-light"
                    },
                );
            }
        }
        assert!(frames.windows(2).all(|pair| pair[0] != pair[1]));
        d.app.0 = None;
        d.ctx.input.time = Some(start + Duration::from_secs(2));
        let idle = d.frame();
        assert!(!idle.repaint && idle.wake.is_none());
    }
}

#[test]
fn activity_states_keep_their_disclosures_and_preview() {
    use cpui::accesskit::Role;
    for (width, dark) in [(700., false), (700., true), (360., false)] {
        let mut d = scene(width, dark);
        let name = if dark {
            "dark"
        } else if width < 400. {
            "narrow"
        } else {
            "light"
        };
        let title = format!("思考中 {}", d.app.thought.preview);
        for _ in 0..4 {
            d.frame();
        }
        assert!(d.app.thought.content.is_none());
        let detail = "已执行 20 步 · 失败 2 次 · 运行 3 条命令 · 1 次网络/MCP 调用";
        let bounds = d.node(Role::Button, detail).bounds().unwrap();
        assert!(bounds.x0 >= 0. && bounds.x1 <= f64::from(width));
        crate::render_tests::save(&d.r, &format!("activity-{name}"));
        d.click(Role::Button, &title);
        for _ in 0..5 {
            d.frame();
        }
        assert!(d.app.thought.expanded);
        crate::render_tests::save(&d.r, &format!("activity-{name}-open"));
        d.app.waiting = true;
        for _ in 0..3 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("activity-{name}-busy"));
        assert!(
            !d.frame().repaint,
            "waiting must not request continuous frames"
        );
        d.app.waiting = false;
        d.app.thought = Thought::new(String::new(), true, None);
        for _ in 0..3 {
            d.frame();
        }
        crate::render_tests::save(&d.r, &format!("activity-{name}-empty"));
    }
}

#[test]
#[ignore = "paired offscreen timing for the work and reasoning rows"]
fn perf_activity_rows() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryThreadCycleTime(handle: isize, cycles: *mut u64) -> i32;
    }
    let cycles = || {
        let mut value = 0;
        // SAFETY: -2 is the calling thread and value lives through the call.
        assert_ne!(unsafe { QueryThreadCycleTime(-2, &mut value) }, 0);
        value
    };
    for state in ["summary", "waiting", "expanded"] {
        let mut d = scene(700., false);
        d.app.waiting = state == "waiting";
        d.app.thought.expanded = state == "expanded";
        let start = Instant::now();
        let mut times = Vec::with_capacity(120);
        let mut ticks = Vec::with_capacity(120);
        let mut phases = Vec::with_capacity(120);
        for i in 0..132 {
            d.ctx.input.time = Some(start + Duration::from_millis(i * 17));
            if !d.app.waiting {
                d.app.thought.delta(" 继续");
            }
            let initial = cycles();
            let now = Instant::now();
            d.frame();
            let elapsed = now.elapsed().as_micros();
            let used = cycles() - initial;
            if i >= 12 {
                times.push(elapsed);
                ticks.push(used);
                phases.push(d.ctx.frame_times());
            }
        }
        times.sort_unstable();
        ticks.sort_unstable();
        println!(
            "activity {state} us={} p95={} cycles={}",
            times[60], times[113], ticks[60]
        );
        let median = |pick: fn(&cpui::FrameTimes) -> Duration| {
            let mut values: Vec<_> = phases.iter().map(pick).collect();
            values.select_nth_unstable(60).1.as_micros()
        };
        println!(
            "activity {state} build={} layout={} prepare={} draw={}",
            median(|p| p.build),
            median(|p| p.layout),
            median(|p| p.prepare),
            median(|p| p.draw),
        );
    }
}
