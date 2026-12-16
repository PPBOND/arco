use super::*;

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
        let error = measure_cold(
            &surface,
            rounds,
            &mut cold_first,
            &mut cold_build,
            &mut cold_total,
        )
        .and_then(|_| measure_warm(&surface, rounds, &mut samples))
        .err();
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

fn measure_cold(
    surface: &Surface,
    rounds: usize,
    cold_first: &mut Vec<f64>,
    cold_build: &mut Vec<f64>,
    cold_total: &mut Vec<f64>,
) -> Result<(), String> {
    for round in 0..rounds {
        let mut bench = prepared(surface)?;
        let (first, total, _) = cycle(&mut bench, &surface.open)?;
        cold_first.push(first.frame);
        cold_build.push(first.build);
        cold_total.push(total.frame);
        if round == 0 {
            bench.save(&format!("{}-cold-open", surface.name));
        }
    }
    Ok(())
}

fn measure_warm(surface: &Surface, rounds: usize, samples: &mut Samples) -> Result<(), String> {
    let mut bench = prepared(surface)?;
    for round in 0..rounds {
        let (first, total, frames) = cycle(&mut bench, &surface.open)?;
        samples.open_first.push(first.frame);
        samples.open_first_build.push(first.build);
        samples.open_total.push(total.frame);
        samples.open_frames.push(frames as f64);
        if round == 0 {
            // Frames come faster than real time here, and a frame moves a
            // transition at most 1/15 s: let a fade-in finish so the picture
            // shows the panel at rest.
            for _ in 0..4 {
                std::thread::sleep(Duration::from_millis(70));
                bench.frame();
            }
            bench.save(&format!("{}-open", surface.name));
        }
        let (first, total, _) = cycle(&mut bench, &surface.close)?;
        samples.close_first.push(first.frame);
        samples.close_total.push(total.frame);
        if round == 0 {
            bench.save(&format!("{}-closed", surface.name));
        }
    }
    Ok(())
}

/// Exercise the sidebar itself, not just a new page assigned before frame construction.
/// Count all work through the first frame containing the requested section heading.
#[test]
#[ignore = "timing benchmark on a Windows render target"]
fn perf_settings_navigation() {
    for custom in [false, true] {
        let mut page = app();
        if !custom {
            page.product.prefs["customThemes"] = json!([]);
        }
        page.product.settings_page = Some("general".into());
        let mut b = Bench::new(page);
        b.settle();
        let mut data = Vec::new();
        let tabs = ["threads", "appearance", "general"].map(|id| {
            let title = assets::text(&b.app.app.product.prefs, &format!("settings.{id}"));
            let pos = b.find(Role::Link, &[&title]).expect("settings link");
            (id, title, pos)
        });
        for round in 0..13 {
            for (id, title, pos) in &tabs {
                b.ctx.input.pointer = Some(*pos);
                (b.ctx.input.pressed, b.ctx.input.down) = (true, true);
                let press = b.frame().0;
                (b.ctx.input.released, b.ctx.input.down) = (true, false);
                let mut total = 0.;
                let mut build = 0.;
                let mut draw = 0.;
                let mut passes = 0;
                for frame in 1..=4 {
                    let cost = b.frame().0;
                    let times = b.ctx.frame_times();
                    passes += times.passes;
                    total += cost.frame;
                    build += cost.build;
                    draw += ms(times.draw);
                    if b.ctx.accessibility().nodes.iter().any(|(_, n)| {
                        n.role() != Role::Link
                            && (n.value() == Some(title.as_str())
                                || n.label() == Some(title.as_str()))
                    }) {
                        data.push(json!({"tab":id,"round":round,"frames":frame,"passes":passes,"press_ms":press.frame,
                            "to_content_ms":total,"build_ms":build,"draw_ms":draw}));
                        break;
                    }
                    assert!(frame < 4, "missing {title}");
                }
            }
        }
        println!("TAB_BENCH {}", json!({"custom":custom,"measurements":data}));
    }
}

/// Alternate between two visible, prepared conversations, then change the
/// in-turn preference using the same pointer events as the actual controls.
#[test]
#[ignore = "timing benchmark on a Windows render target"]
fn perf_thread_selection() {
    for count in [512, 3000] {
        let mut page = app();
        let ids = prepare_sessions(count, &mut page);
        let (backend, mut commands) = crate::backend::Backend::recording();
        page.backend = Some(backend);
        page.product.connected = true;
        let mut b = Bench::new(page);
        b.settle();
        let mut rows = Vec::new();
        for mode in ["sidebar", "setting", "quota"] {
            let (role, labels) = if mode == "sidebar" {
                (Role::Link, [ids[0].title.as_str(), ids[1].title.as_str()])
            } else {
                b.app.app.product.settings_page = Some("threads".into());
                b.settle();
                if mode == "setting" {
                    (Role::RadioButton, ["引导", "加入队列"])
                } else {
                    (Role::RadioButton, ["已用", "剩余"])
                }
            };
            let points = labels.map(|label| {
                b.find(role, &[label])
                    .unwrap_or_else(|| panic!("missing {label} {:?}", b.labels(role)))
            });
            for i in 0..24 {
                let n = i % 2;
                b.ctx.input.pointer = Some(points[n]);
                (b.ctx.input.pressed, b.ctx.input.down) = (true, true);
                let press = b.frame().0;
                (b.ctx.input.released, b.ctx.input.down) = (true, false);
                let release = b.frame().0;
                let phases = b.ctx.frame_times();
                select_session(mode, &mut b, &ids, n);
                let mut writes = 0;
                while let Ok(command) = commands.try_recv() {
                    if let Command::Rpc(id, "prefs.set", _) = command {
                        writes += 1;
                        b.app.app.receive_reply(id, json!({}));
                    }
                }
                rows.push(json!({"writes":writes,"mode":mode,"iteration":i,"press":press.frame,"release":release.frame,
                    "build":release.build,"layout":ms(phases.layout),"draw":ms(phases.draw),"passes":phases.passes}));
            }
        }
        println!("SWAP_BENCH {}", json!({"count":count,"measurements":rows}));
    }
}

fn prepare_sessions(count: usize, page: &mut Conversation) -> [arco_proto::ThreadSummary; 2] {
    if count > 512 {
        page.upsert((512..count).map(summary).collect());
    }
    page.product.prefs["sidebarActivityDays"] = json!(0);
    page.product.catalogue.projects[0].thread_count = count as u32;
    page.product.catalogue.projects[0].root_thread_count = count as u32;
    let ids = [summary(0), summary(1)];
    for thread in &ids {
        page.open(thread.id.clone());
        page.timeline = Timeline::default();
        for i in 0..50 {
            page.timeline.set(Item {
                id: format!("message-{i}"),
                ordinal: i,
                ts: None,
                turn_id: None,
                kind: ItemKind::AgentMessage {
                    text: format!("{} · 会话 {i}", thread.title),
                    streaming: false,
                },
            });
        }
        page.opening = false;
        page.snapshot_ready = true;
    }
    ids
}

fn select_session(
    mode: &str,
    b: &mut crate::panel_perf_tests::Bench,
    ids: &[arco_proto::ThreadSummary; 2],
    n: usize,
) {
    if mode == "sidebar" {
        assert_eq!(b.app.app.selected, ids[n].id);
        assert!(!b.app.app.opening);
    } else if mode == "quota" {
        assert_eq!(
            b.app.app.product.prefs["usageDisplay"],
            ["used", "remaining"][n]
        );
    } else {
        assert_eq!(
            b.app.app.product.prefs["runningSendMode"],
            ["steer", "queue"][n]
        );
    }
}
