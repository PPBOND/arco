use super::*;

const FLOW: &str = "flowchart LR\n  A[开始] --> B{Check}\n  B -->|yes| C[Done]\n";
/// Wider than any of these diagrams at 150%.
const WIDE: u32 = 4096;

fn style(dark: bool, width: u32) -> Style {
    Style {
        dark,
        scale: 150,
        width,
    }
}

fn idle() -> Waker {
    Waker::new(|| {})
}

/// Polls `source` the way rows do on each frame until `done` accepts what it shows.
fn settle(
    cache: &mut Cache,
    source: &str,
    style: Style,
    done: impl Fn(&Shown) -> bool,
) -> (Shown, Vec<Option<(f32, f32)>>) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut sizes = Vec::new();
    loop {
        let shown = cache.get(source, style, 0, idle);
        if done(&shown) {
            return (shown, sizes);
        }
        if let Shown::Pending { size, .. } = shown {
            sizes.push(size);
        }
        assert!(
            Instant::now() < deadline,
            "The diagram thread did not finish"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn drawn(shown: &Shown) -> bool {
    !matches!(shown, Shown::Pending { .. })
}

#[test]
fn a_diagram_is_drawn_off_the_ui_thread_at_the_window_scale_and_then_reused() {
    let mut cache = Cache::default();
    let started = Instant::now();
    let first = cache.get(FLOW, style(false, WIDE), 0, idle);
    assert!(
        started.elapsed() < Duration::from_millis(50),
        "Asking for a diagram returns at once"
    );
    // Another test may hold the thread, which only makes this ask again on a later frame.
    assert!(matches!(first, Shown::Pending { size: None, .. }));
    let (shown, sizes) = settle(&mut cache, FLOW, style(false, WIDE), drawn);
    let Shown::Ready {
        bitmap,
        width,
        height,
    } = shown
    else {
        panic!("A flowchart with Chinese and Latin labels draws")
    };
    assert!(width > 50. && height > 20.);
    // Shown at its logical size, the bitmap covers the same device pixels: no scaling.
    let (w, h) = bitmap.size();
    assert_eq!((w as f32 / 1.5, h as f32 / 1.5), (width, height));
    // The size shown while it is drawn is the size it is drawn at.
    assert!(sizes.iter().flatten().all(|&size| size == (width, height)));
    let pixels = w as usize * h as usize;
    assert_eq!(cache.bytes(), pixels * 4);
    // Shapes and dark text drawn on a transparent ground, not an empty or failed canvas.
    let rgba = bitmap.rgba();
    let painted = rgba.chunks(4).filter(|p| p[3] > 0).count();
    let ink = rgba
        .chunks(4)
        .filter(|p| p[3] > 200 && u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) < 200)
        .count();
    assert!(painted > pixels / 10, "{painted} of {pixels} pixels drawn");
    assert!(ink > 200, "{ink} dark pixels of labels and edges");
    snapshot("diagram-light", &bitmap);

    let started = Instant::now();
    assert!(matches!(
        cache.get(FLOW, style(false, WIDE), 0, || panic!(
            "A drawn diagram is not drawn again"
        )),
        Shown::Ready { .. }
    ));
    assert!(started.elapsed() < Duration::from_millis(5));
    // The dark theme is drawn separately, never standing in for the light one.
    assert!(matches!(
        cache.get(FLOW, style(true, WIDE), 0, idle),
        Shown::Pending { .. }
    ));
    let (dark, _) = settle(&mut cache, FLOW, style(true, WIDE), drawn);
    let Shown::Ready { bitmap: dark, .. } = dark else {
        panic!("The dark theme draws too")
    };
    assert_eq!(dark.size(), (w, h));
    snapshot("diagram-dark", &dark);
}

#[test]
fn a_diagram_wider_than_the_answer_is_drawn_at_its_width_and_the_wider_one_stands_in() {
    let mut cache = Cache::default();
    let (wide, _) = settle(&mut cache, FLOW, style(false, WIDE), drawn);
    let Shown::Ready {
        bitmap: wide,
        width,
        height,
    } = wide
    else {
        panic!("The flowchart draws")
    };
    let narrow = 320;
    assert!(
        wide.size().0 > narrow,
        "The fixture is wider than the answer"
    );
    // At once, the wider bitmap stands in; the painter fits it to the room.
    let pending = cache.get(FLOW, style(false, narrow), 0, idle);
    let Shown::Ready {
        bitmap: standing,
        width: shown,
        ..
    } = cache.or_previous(FLOW, style(false, narrow), pending)
    else {
        panic!("The diagram drawn for the wider window stands in")
    };
    assert_eq!(
        (standing.size(), shown),
        (wide.size(), width),
        "It is the wider bitmap"
    );
    let (fitted, _) = settle(
        &mut cache,
        FLOW,
        style(false, narrow),
        |shown| matches!(shown, Shown::Ready { bitmap, .. } if bitmap.size().0 <= narrow),
    );
    let Shown::Ready {
        bitmap,
        width: fitted_width,
        height: fitted_height,
    } = fitted
    else {
        unreachable!()
    };
    let (w, h) = bitmap.size();
    assert!(
        (narrow - 1..=narrow).contains(&w),
        "{w} pixels for a {narrow}-pixel answer"
    );
    assert!((h as f32 / w as f32 - height / width).abs() < 0.02);
    assert_eq!(
        (fitted_width, fitted_height),
        (w as f32 / 1.5, h as f32 / 1.5)
    );
}

fn queued(cache: &mut Cache, source: &str, seen: Instant) -> (Weak<()>, SyncSender<Reply>) {
    let (sender, replies) = mpsc::sync_channel(2);
    let alive = Arc::new(());
    let job = Arc::downgrade(&alive);
    cache.entries.entry(source.into()).or_default().push(Entry {
        style: style(false, WIDE),
        state: State::Queued {
            replies,
            size: None,
            owner: Some(0),
            _alive: alive,
        },
        used: 1,
        seen,
    });
    (job, sender)
}

fn request_narrow(cache: &mut Cache, row: u64, job: &Weak<()>) {
    // Other tests share the thread; a full queue keeps the old job until the new one is taken.
    let deadline = Instant::now() + Duration::from_secs(20);
    while let Shown::Pending { retry: true, .. } = cache.get(FLOW, style(false, 640), row, idle) {
        assert_eq!(job.strong_count(), 1, "Kept while the new job waits");
        assert!(Instant::now() < deadline, "The diagram thread stayed busy");
        std::thread::sleep(Duration::from_millis(2));
        cache.get(FLOW, style(false, WIDE), 0, idle);
    }
}

#[test]
fn asking_at_a_new_width_drops_the_job_queued_for_the_old_one() {
    let mut cache = Cache::default();
    let (job, _sender) = queued(&mut cache, FLOW, Instant::now());
    request_narrow(&mut cache, 0, &job);
    assert_eq!(job.strong_count(), 0, "The wider job is dropped");
    assert_eq!(cache.entries[FLOW].len(), 1);
    assert!(cache.entries[FLOW][0].style == style(false, 640));
    settle(&mut cache, FLOW, style(false, 640), drawn);
}

#[test]
fn split_rows_keep_independent_and_shared_diagram_jobs_on_resize() {
    for shared in [false, true] {
        let mut cache = Cache::default();
        let (job, sender) = queued(&mut cache, FLOW, Instant::now());
        if shared {
            cache.get(FLOW, style(false, WIDE), 1, || panic!("already queued"));
        }
        // Row 1 asks at its own width, or row 0 resizes while row 1 still wants the original.
        request_narrow(&mut cache, if shared { 0 } else { 1 }, &job);
        assert_eq!(job.strong_count(), 1);
        assert_eq!(cache.entries[FLOW].len(), 2);
        assert!(sender.try_send(Reply::Size(300., 200.)).is_ok());
        assert!(matches!(
            cache.get(FLOW, style(false, WIDE), 1, || panic!("job lost")),
            Shown::Pending { size, .. } if size == Some((300., 200.))
        ));
    }
}

#[test]
fn a_source_the_renderer_cannot_draw_fails_and_stays_failed() {
    let mut cache = Cache::default();
    let source = "this is not a diagram ->";
    let (shown, _) = settle(&mut cache, source, style(false, WIDE), drawn);
    assert!(matches!(shown, Shown::Failed));
    assert!(matches!(
        cache.get(source, style(false, WIDE), 0, || panic!("No second try")),
        Shown::Failed
    ));
}

fn ready(cache: &mut Cache, source: &str, side: u32, used: u64) {
    cache.entries.entry(source.into()).or_default().push(Entry {
        style: style(false, WIDE),
        state: State::Ready(
            Bitmap::from_rgba(side, side, vec![0; side as usize * side as usize * 4]).unwrap(),
        ),
        used,
        seen: Instant::now(),
    });
}

#[test]
fn the_cache_keeps_its_budget_by_dropping_the_diagram_used_longest_ago() {
    let mut cache = Cache::default();
    // Three 1,536-pixel squares are 9 MiB each: two fit in the 24 MiB budget.
    for (n, source) in ["a", "b", "c"].into_iter().enumerate() {
        ready(&mut cache, source, 1536, n as u64 + 1);
    }
    cache.clock = 4;
    assert!(matches!(
        cache.get("a", style(false, WIDE), 0, || panic!("cached")),
        Shown::Ready { .. }
    ));
    cache.prune();
    assert!(cache.bytes() <= BUDGET);
    assert!(
        cache.entries.contains_key("a"),
        "The diagram just used stays"
    );
    assert!(
        !cache.entries.contains_key("b"),
        "The one used longest ago goes"
    );
    assert!(cache.entries.contains_key("c"));

    let mut many = Cache::default();
    for n in 0..ENTRIES + 5 {
        ready(&mut many, &n.to_string(), 1, n as u64);
    }
    many.clock = 1000;
    many.prune();
    assert_eq!(many.entries.values().flatten().count(), ENTRIES);
    assert!(!many.entries.contains_key("0"));
}

#[test]
fn a_queued_diagram_that_scrolled_away_is_dropped_before_the_thread_reaches_it() {
    let mut cache = Cache::default();
    let (job, _sender) = queued(&mut cache, "old", Instant::now() - UNSEEN * 2);
    cache.forget_unseen(Instant::now());
    assert!(cache.entries.is_empty());
    assert_eq!(
        job.strong_count(),
        0,
        "The thread sees the job is no longer wanted"
    );
}

/// With `ARCO_SNAPSHOT_DIR`, writes the bitmap for a look.
fn snapshot(name: &str, bitmap: &Bitmap) {
    let Some(directory) = std::env::var_os("ARCO_SNAPSHOT_DIR") else {
        return;
    };
    std::fs::create_dir_all(&directory).unwrap();
    let file = std::fs::File::create(std::path::Path::new(&directory).join(format!("{name}.png")))
        .unwrap();
    let (w, h) = bitmap.size();
    let mut encoder = png::Encoder::new(file, w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .unwrap()
        .write_image_data(bitmap.rgba())
        .unwrap();
}
