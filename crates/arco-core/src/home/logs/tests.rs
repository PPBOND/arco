use super::*;
use arco_proto::RawDirection;
use serde_json::json;

fn home() -> (tempfile::TempDir, Home) {
    let root = tempfile::tempdir().unwrap();
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    (root, home)
}

fn texts(entries: &[RawEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.text.as_str()).collect()
}

/// The log of one session of an agent's process, with the handshake that every session shows.
fn session(room: usize) -> (WireLog, Arc<WireLog>) {
    let process = WireLog::new(room).multiplexed();
    process.record(RawDirection::Spawn, "spawn".into());
    let start = json!({"id": 1, "method": "initialize"});
    process.record(RawDirection::Sent, start.to_string());
    let session = process.session("one");
    (process, session)
}

fn update(process: &WireLog, index: usize, size: usize) {
    let text = format!("{index} 你好\n{}", "x".repeat(size));
    let params = json!({"sessionId": "one", "text": text});
    let message = json!({"method": "session/update", "params": params});
    process.record(RawDirection::Received, message.to_string());
}

#[test]
fn a_running_log_grows_by_its_new_entries_and_ends_as_the_log() {
    let (_root, home) = home();
    let path = home.raw_path("t");
    let (process, log) = session(16 * 1024);
    let mut saved = RawSave::default();
    // A small generator is enough: bursts of 0 to 7 entries of 0 to 900 bytes between saves.
    let mut seed = 7_u64;
    let mut next = |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (seed >> 33) % below
    };
    let (mut index, mut added, mut replaced) = (0, 0, 0);
    for round in 0..400 {
        for _ in 0..next(8) {
            update(&process, index, next(900) as usize);
            index += 1;
        }
        let before = fs::read(&path).unwrap_or_default();
        let end = round % 97 == 96;
        home.save_raw("t", &log, &mut saved, end).unwrap();
        let after = fs::read(&path).unwrap();
        if before.is_empty() || !after.starts_with(&before) {
            replaced += 1;
        } else {
            added += 1;
        }
        // The file always ends with everything that the log holds, and never keeps much more.
        let (held, file) = (log.snapshot(), home.read_raw("t").unwrap());
        let (held, file) = (texts(&held), texts(&file));
        let handshake = 2;
        assert_eq!(file[..handshake], held[..handshake], "{round}");
        assert!(file.ends_with(&held[handshake..]), "{round}");
        assert!(after.len() < 60 * 1024, "{round}: {}", after.len());
        if end {
            assert_eq!(file, held, "{round}");
        }
    }
    assert!(added > replaced * 5, "{added} added, {replaced} replaced");
}

#[test]
fn a_save_that_cannot_go_on_writes_the_whole_log() {
    let (_root, home) = home();
    let path = home.raw_path("t");
    let (process, log) = session(64 * 1024);
    let mut saved = RawSave::default();
    let same = |home: &Home, log: &WireLog| {
        assert_eq!(texts(&home.read_raw("t").unwrap()), texts(&log.snapshot()));
    };
    update(&process, 0, 10);
    home.save_raw("t", &log, &mut saved, false).unwrap();
    same(&home, &log);
    // Someone else wrote to the file, or it is gone.
    fs::write(&path, "{}\n").unwrap();
    update(&process, 1, 10);
    home.save_raw("t", &log, &mut saved, false).unwrap();
    same(&home, &log);
    home.remove_raw("t").unwrap();
    update(&process, 2, 10);
    home.save_raw("t", &log, &mut saved, false).unwrap();
    same(&home, &log);
    // The same without anything new, while the session runs and when it ends.
    for end in [false, true] {
        home.remove_raw("t").unwrap();
        home.save_raw("t", &log, &mut saved, end).unwrap();
        same(&home, &log);
        fs::write(&path, "{}\n").unwrap();
        home.save_raw("t", &log, &mut saved, end).unwrap();
        same(&home, &log);
    }
    // More came between two saves than the log can hold.
    for index in 3..400 {
        update(&process, index, 400);
    }
    home.save_raw("t", &log, &mut saved, false).unwrap();
    same(&home, &log);
    // Another session of the conversation begins a log of its own.
    let (other, second) = session(64 * 1024);
    update(&other, 1000, 10);
    home.save_raw("t", &second, &mut saved, false).unwrap();
    same(&home, &second);
}

#[test]
fn a_line_that_was_cut_off_costs_only_itself() {
    let (_root, home) = home();
    let path = home.raw_path("t");
    let (process, log) = session(64 * 1024);
    update(&process, 0, 10);
    let mut saved = RawSave::default();
    home.save_raw("t", &log, &mut saved, false).unwrap();
    let whole = fs::read(&path).unwrap();
    let last = whole[..whole.len() - 1]
        .iter()
        .rposition(|byte| *byte == b'\n')
        .unwrap()
        + 1;
    // Without only its end the last line still says everything.
    for (cut, left) in [(last + 1, 2), (whole.len() - 1, 3)] {
        fs::write(&path, &whole[..cut]).unwrap();
        assert_eq!(home.read_raw("t").unwrap().len(), left, "{cut}");
    }
    // A broken line hides none of those behind it.
    let broken = [&whole[..last], b"{\"ts\":\n", &whole[last..]].concat();
    fs::write(&path, broken).unwrap();
    assert_eq!(texts(&home.read_raw("t").unwrap()), texts(&log.snapshot()));
    // A power failure can leave room that was never written.
    let mut hole = whole[..last].to_vec();
    hole.extend([0; 40]);
    hole.push(b'\n');
    fs::write(&path, hole).unwrap();
    assert_eq!(home.read_raw("t").unwrap().len(), 2);
}

#[test]
fn the_core_log_keeps_its_newest_lines_in_a_bounded_file() {
    let (_root, home) = home();
    let path = home.root().join("logs/core.log");
    let mut rewritten = 0;
    let mut length = 0;
    for index in 0..9000 {
        home.log(&format!("line {index} {}", "y".repeat(index % 120)));
        if index % 100 == 0 {
            let now = fs::metadata(&path).unwrap().len();
            assert!(now <= CORE_LOG as u64);
            rewritten += usize::from(now < length);
            length = now;
        }
    }
    let text = fs::read_to_string(&path).unwrap();
    assert!(rewritten > 3 && text.len() > CORE_LOG / 2);
    let numbers: Vec<usize> = text
        .lines()
        .map(|line| line.split(' ').nth(2).unwrap().parse().unwrap())
        .collect();
    assert_eq!(*numbers.last().unwrap(), 8999);
    assert!(numbers.windows(2).all(|pair| pair[0] + 1 == pair[1]));
    // A line that leaves no room for others.
    home.log(&"z".repeat(CORE_LOG));
    assert_eq!(fs::metadata(&path).unwrap().len(), CORE_LOG as u64);
    home.log(&"界".repeat(CORE_LOG / 3 + 1));
    let clipped = fs::read_to_string(&path).unwrap();
    assert!((CORE_LOG - 2..=CORE_LOG).contains(&clipped.len()));
    assert!(clipped.ends_with("界...\n"));
    home.log("next");
    assert!(fs::read_to_string(&path).unwrap().ends_with(" next\n"));
}

/// Prints what a save of a full log takes with some new entries, as a whole and as an addition.
#[test]
#[ignore = "timing on this disk; run alone in a release build"]
fn save_timing() {
    let (_root, home) = home();
    let (process, log) = session(4 * 1024 * 1024);
    let mut index = 0;
    let mut grow = |entries: usize| {
        for _ in 0..entries {
            update(&process, index, 200);
            index += 1;
        }
    };
    grow(20_000);
    let mut saved = RawSave::default();
    home.save_raw("added", &log, &mut saved, false).unwrap();
    let mut times = [Vec::new(), Vec::new(), Vec::new()];
    let mut time = |kind: usize, run: &mut dyn FnMut()| {
        let started = std::time::Instant::now();
        run();
        times[kind].push(started.elapsed().as_secs_f64() * 1000.);
    };
    for _ in 0..15 {
        grow(15);
        time(0, &mut || home.write_raw("whole", &log.snapshot()).unwrap());
        time(1, &mut || {
            home.save_raw("added", &log, &mut saved, false).unwrap()
        });
    }
    for _ in 0..4000 {
        time(2, &mut || home.log(&"y".repeat(90)));
    }
    for (name, times) in ["whole", "added", "core.log line"].iter().zip(&mut times) {
        times.sort_by(f64::total_cmp);
        let (sum, middle) = (times.iter().sum::<f64>(), times[times.len() / 2]);
        let mean = sum / times.len() as f64;
        println!("{name}: median {middle:.3} ms, mean {mean:.3} ms");
    }
}
