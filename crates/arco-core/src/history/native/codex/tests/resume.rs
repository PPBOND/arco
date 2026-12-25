use super::*;
use std::io::Write;

const ID: &str = "01a07c95-7d45-7983-a759-ad414c92947e";

#[test]
fn a_scan_that_knows_the_rows_lists_what_a_fresh_one_lists() {
    // Without types, and as Codex declares them, which lets a scan read only the heads of rows.
    known_rows(
        "id TEXT PRIMARY KEY, source, title, preview, first_user_message,
         name, archived, updated_at_ms, \"odd \"\"name\"\"\"",
    );
    known_rows(
        "id TEXT PRIMARY KEY, source TEXT, title TEXT, preview TEXT, first_user_message TEXT,
         name TEXT, archived INTEGER, updated_at_ms INTEGER, \"odd \"\"name\"\"\" INTEGER",
    );
}

/// Codex writes these with the time, but a list shows them, and indexes hold them.
#[test]
fn a_scan_sees_another_creation_time_and_another_parent() {
    let root = tempfile::tempdir().unwrap();
    let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, source TEXT, title TEXT, created_at_ms INTEGER,
                updated_at_ms INTEGER, attached_thread_parent_id TEXT);
             INSERT INTO threads VALUES ('child', 'cli', 'Child', 5000, 9000, 'one');",
        )
        .unwrap();
    let cache = StoreCache::default();
    let scan = || {
        let mut found = super::super::inventory(root.path(), false, &cache).unwrap();
        let file = found.files.remove("child").unwrap();
        let record = file.record.unwrap();
        (file.mark, record.created_at, record.parent_native_id)
    };
    let first = scan();
    assert_eq!(scan(), first);
    state
        .execute("UPDATE threads SET created_at_ms=5001", [])
        .unwrap();
    let second = scan();
    assert_eq!(second.1, Some(5001));
    assert_ne!(second.0, first.0);
    state
        .execute("UPDATE threads SET attached_thread_parent_id='two'", [])
        .unwrap();
    assert_eq!(scan().2.as_deref(), Some("two"));
}

/// Another program can change them while Arco has the conversation closed.
#[test]
fn the_model_and_effort_that_codex_keeps_are_read_from_the_home_of_the_conversation() {
    let (older, home) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let state = Connection::open(older.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, model TEXT);
             INSERT INTO threads VALUES ('early', 'astra');",
        )
        .unwrap();
    let state = Connection::open(home.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(
            "CREATE TABLE threads(id TEXT PRIMARY KEY, model TEXT, reasoning_effort TEXT);
             INSERT INTO threads VALUES ('kept', 'astra', 'ultra'), ('unset', 'astra', NULL);",
        )
        .unwrap();
    let roots = [older.path().to_owned(), home.path().to_owned()];
    let kept = |id: &str| {
        let kept = super::super::kept_settings(&roots, id).unwrap();
        let kept = kept.into_iter().map(|(id, value)| [id, value]);
        kept.flatten().collect::<Vec<_>>()
    };
    assert_eq!(kept("kept"), ["effort", "ultra", "model", "astra"]);
    assert_eq!(kept("early"), ["model", "astra"]);
    assert_eq!(kept("unset"), ["model", "astra"]);
    assert!(kept("unknown").is_empty());
    state
        .execute("UPDATE threads SET reasoning_effort='low'", [])
        .unwrap();
    assert_eq!(kept("kept"), ["effort", "low", "model", "astra"]);
}

fn known_rows(columns: &str) {
    let root = tempfile::tempdir().unwrap();
    let state = Connection::open(root.path().join("state_5.sqlite")).unwrap();
    state
        .execute_batch(&format!("CREATE TABLE threads({columns});"))
        .unwrap();
    let long = "长".repeat(5000);
    for (id, source) in [("kept", "cli"), ("gone", "cli"), ("web", "chatgpt")] {
        state
            .execute(
                "INSERT INTO threads VALUES (?1,?2,?3,?3,?3,NULL,0,1,NULL)",
                [id, source, &long],
            )
            .unwrap();
    }
    let cache = StoreCache::default();
    let scan = || {
        let known = super::super::inventory(root.path(), false, &cache).unwrap();
        let fresh = inventory(root.path(), false).unwrap();
        let list = |found: &Inventory| {
            let mut rows: Vec<_> = found
                .files
                .iter()
                .map(|(id, file)| {
                    let record = file.record.clone().unwrap();
                    (
                        id.clone(),
                        file.mark.clone(),
                        file.archived,
                        record.title,
                        record.preview,
                    )
                })
                .collect();
            rows.sort();
            rows
        };
        let rows = list(&known);
        assert_eq!(rows, list(&fresh));
        rows
    };
    let first = scan();
    assert_eq!(scan(), first);
    let kept = first.iter().find(|row| row.0 == "kept").unwrap();
    assert_eq!(kept.3.chars().count(), SessionRecord::TITLE_CHARS);
    assert_eq!(
        kept.4.as_ref().unwrap().chars().count(),
        SessionRecord::PREVIEW_CHARS
    );
    let mut previous = first;
    for change in [
        // Renaming a conversation changes neither its other columns nor its time.
        "UPDATE threads SET title='Short' WHERE id='kept'",
        "UPDATE threads SET name='Nomen' WHERE id='kept'",
        "UPDATE threads SET name='Named' WHERE id='kept'",
        "UPDATE threads SET archived=1 WHERE id='kept'",
        "UPDATE threads SET updated_at_ms=2 WHERE id='kept'",
        "DELETE FROM threads WHERE id='gone'",
    ] {
        state.execute(change, []).unwrap();
        let next = scan();
        assert_ne!(next, previous, "{change}");
        previous = next;
    }
    assert_eq!(previous.len(), 1);
    assert_eq!((previous[0].2, previous[0].3.as_str()), (true, "Named"));
}

#[test]
fn usage_continues_from_the_last_read_and_restarts_after_a_rewrite() {
    let root = tempfile::tempdir().unwrap();
    let path = root
        .path()
        .join(format!("rollout-2026-09-07T00-00-00-{ID}.jsonl"));
    let parts = std::slice::from_ref(&path);
    let event = |payload: Value| json!({"type":"event_msg","payload":payload}).to_string();
    let tokens = |output: u64| {
        event(json!({"type":"token_count","info":{"total_token_usage":{"output_tokens":output}}}))
    };
    let turn = |kind: &str, id: &str| event(json!({"type":kind,"turn_id":id,"duration_ms":2000}));
    let append = |text: &str| {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    let cache = StoreCache::default();
    // Whatever was read before, the result is that of reading the whole file.
    let read = |wanted: &str| {
        let followed = told(&cache, parts, Some(wanted)).unwrap();
        let fresh = told(&StoreCache::default(), parts, Some(wanted)).unwrap();
        assert_eq!(followed.usage, fresh.usage);
        assert_eq!(followed.items.len(), fresh.items.len());
        let output = followed.usage.total.and_then(|total| total.output);
        let speed = followed.usage.output_speed.map(|speed| speed.tokens);
        (output, speed, followed.items.len())
    };
    // A quote of an event in tool output is not an event.
    let quoted =
        json!({"type":"response_item","payload":{"type":"message","text":turn("turn_failed","a")}});
    append(&format!(
        "{quoted}\n{}\n{}\n",
        tokens(100),
        turn("task_started", "a")
    ));
    assert_eq!(read("a"), (Some(100), None, 0));
    append(&format!("{}\n", tokens(150)));
    assert_eq!(read("a"), (Some(150), None, 0));
    // The turn began before the last read, and its end is still being written.
    let end = turn("task_complete", "a");
    append(&end[..20]);
    assert_eq!(read("a"), (Some(150), None, 0));
    append(&end[20..]);
    assert_eq!(read("a"), (Some(150), Some(50), 1));
    append("\n");
    assert_eq!(read("a"), (Some(150), Some(50), 1));
    append(&format!(
        "{}\n{}\n",
        turn("task_started", "b"),
        turn("turn_aborted", "b")
    ));
    // The projection can still be at the turn before.
    assert_eq!(read("a").2, 1);
    assert_eq!(read("b").2, 1);
    fs::write(&path, format!("{}\n", tokens(7))).unwrap();
    assert_eq!(read("a"), (Some(7), None, 0));
}

/// Prints what a scan of a real Codex folder takes, and a digest of what it found to compare two
/// versions with. It only reads.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn inventory_timing() {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let cache = StoreCache::default();
    let mut found = super::super::inventory(&root, false, &cache).unwrap();
    let mut times = Vec::new();
    for _ in 0..21 {
        let started = std::time::Instant::now();
        found = super::super::inventory(&root, false, &cache).unwrap();
        times.push(started.elapsed().as_secs_f64() * 1000.);
    }
    let part = |name: &str, run: &mut dyn FnMut()| {
        println!("  {name}: {:.2} ms", median(11, run));
    };
    let sessions = root.join("sessions");
    part("folders", &mut || {
        visit_rollouts(&sessions, |_, _, _| {}).unwrap();
    });
    part("folders and marks", &mut || {
        visit_rollouts(&sessions, |_, path, entry| {
            listed_mark(&path, entry);
        })
        .unwrap();
    });
    let stores = databases(&root).unwrap();
    part("finding the databases", &mut || {
        databases(&root).unwrap();
    });
    if let Some(path) = &stores.state {
        part("opening the state", &mut || {
            open_readonly(path)
                .unwrap()
                .prepare("SELECT id FROM threads")
                .unwrap();
        });
        // The scan has listed the files before.
        let mut times: Vec<_> = (0..11)
            .map(|_| {
                let mut files = HashMap::new();
                visit_rollouts(&sessions, |id, path, entry| {
                    let mark = listed_mark(&path, entry).unwrap();
                    let id = id.to_owned();
                    insert_marked_file(&mut files, id, vec![path], &mark, String::new(), false);
                })
                .unwrap();
                let started = std::time::Instant::now();
                read_state(path, &mut files, &mut HashSet::new(), None, &cache).unwrap();
                started.elapsed().as_secs_f64() * 1000.
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("  the state: {:.2} ms", times[5]);
        let conn = open_readonly(path).unwrap();
        let brief = brief_rows(&conn).unwrap();
        for query in [brief.query].into_iter().chain(brief.indexed) {
            let name: String = query.chars().take(36).collect();
            part(&name, &mut || {
                let mut rows = conn.prepare(&query).unwrap();
                let mut rows = rows.query([]).unwrap();
                while rows.next().unwrap().is_some() {}
            });
        }
    }
    if let Some(path) = &stores.history {
        let conn = open_readonly(path).unwrap();
        part("the projection", &mut || {
            let query =
                "SELECT thread_id, next_rollout_ordinal FROM thread_history_projection_state";
            let mut rows = conn.prepare(query).unwrap();
            let mut rows = rows.query([]).unwrap();
            while rows.next().unwrap().is_some() {}
        });
    }
    let mut files: Vec<_> = found
        .files
        .iter()
        .map(|(id, file)| (id, &file.mark, file.archived, file.paths.len()))
        .collect();
    files.sort_unstable();
    let mut digest = DefaultHasher::new();
    files.hash(&mut digest);
    times.sort_by(f64::total_cmp);
    println!(
        "{} conversations, digest {:x}, median {:.2} ms, p90 {:.2} ms",
        files.len(),
        digest.finish(),
        times[times.len() / 2],
        times[times.len() * 9 / 10]
    );
}

fn median(runs: usize, run: &mut dyn FnMut()) -> f64 {
    let mut times: Vec<_> = (0..runs)
        .map(|_| {
            let started = std::time::Instant::now();
            run();
            started.elapsed().as_secs_f64() * 1000.
        })
        .collect();
    times.sort_by(f64::total_cmp);
    times[runs / 2]
}

/// Most lines are passed over by their start. The others have to tell the same as all of them, also
/// while Codex is still writing the last one.
#[test]
fn a_log_is_the_same_without_the_lines_that_tell_nothing() {
    let long = "word ".repeat(1000);
    let line = |number: usize, kind: &str, payload: &str| {
        format!(
            r#"{{"timestamp":"2026-12-24T00:00:00Z","ordinal":{number},"type":"{kind}","payload":{payload}}}"#
        )
    };
    let count = |tokens: usize| {
        format!(
            r#"{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{tokens},"output_tokens":{tokens},"total_tokens":{tokens}}},"model_context_window":1000}}}}"#
        )
    };
    let quoted = r#"{\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\"}}"#;
    let lines = [
        line(1, "event_msg", r#"{"type":"task_started","turn_id":"one"}"#),
        line(2, "event_msg", &count(10)),
        line(
            3,
            "response_item",
            &format!(r#"{{"type":"function_call_output","output":"{quoted} {long}"}}"#),
        ),
        line(
            4,
            "event_msg",
            &format!(
                r#"{{"type":"item_completed","item":{{"type":"token_count","text":"{long}"}}}}"#
            ),
        ),
        line(
            5,
            "response_item",
            r#"{"type":"agent_message","id":"m","author":"/root","recipient":"/root/a","content":[{"type":"input_text","text":"Look again"}]}"#,
        ),
        line(6, "compacted", &format!(r#"{{"message":"{long}"}}"#)),
        line(7, "event_msg", &count(30)),
        line(
            8,
            "event_msg",
            r#"{"type":"task_complete","turn_id":"one","duration_ms":20}"#,
        ),
        // Another order, as other programs write it.
        format!(
            r#"{{"ordinal":9,"payload":{},"timestamp":"2026-12-24T00:00:00Z","type":"event_msg"}}"#,
            count(50)
        ),
        line(
            10,
            "event_msg",
            r#"{"type":"turn_aborted","turn_id":"two"}"#,
        ),
    ];
    let span = Span::whole(ID, None);
    let halves = [
        String::new(),
        lines[2][..700].to_owned(),
        lines[2][..100].to_owned(),
        lines[6][..150].to_owned(),
        lines[6].clone(),
    ];
    for half in &halves {
        let whole = lines.join("\n") + "\n";
        let mut all = UsageLog::default();
        lines
            .iter()
            .for_each(|line| all.observe(line.as_bytes(), &span));
        assert_eq!(all.mail.len(), 1);
        assert!(!all.transcript(Some("two")).items.is_empty());
        for block in [7, 600, BLOCK] {
            let text = format!("{whole}{half}");
            let mut reader = BufReader::with_capacity(block, text.as_bytes());
            let mut read = UsageLog::default();
            let mut last = Vec::new();
            let bytes = read.read(&mut reader, &span, &mut last).unwrap();
            assert_eq!(bytes, whole.len() as u64);
            assert_eq!(format!("{read:?}"), format!("{all:?}"));
            // A half line that tells nothing need not be kept.
            assert!(last.is_empty() || last == half.as_bytes());
            assert_eq!(last.is_empty(), half.is_empty() || half.len() == 700);
        }
    }
}

/// The same for the files in a Codex folder. It prints how long both take, and no contents.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn logs_of_real_files_are_the_same() {
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let mut files = Vec::new();
    for folder in ["sessions", "archived_sessions"] {
        visit_rollouts(&root.join(folder), |_, path, _| files.push(path)).unwrap();
    }
    let span = Span::whole(ID, None);
    let mut times = [0.; 2];
    for path in &files {
        let packed = path.extension().is_some_and(|ext| ext == "zst");
        let started = std::time::Instant::now();
        let mut all = UsageLog::default();
        // Codex can add to a plain one between the two reads.
        let end = if packed {
            u64::MAX
        } else {
            fs::metadata(path).unwrap().len()
        };
        for line in lines_from(path, 0, end).unwrap() {
            all.observe(&line.unwrap(), &span);
        }
        times[0] += started.elapsed().as_secs_f64();
        let started = std::time::Instant::now();
        let (mut read, mut last) = (UsageLog::default(), Vec::new());
        let mut reader = reader_from(path, 0, end).unwrap();
        read.read(&mut reader, &span, &mut last).unwrap();
        read.observe(&last, &span);
        times[1] += started.elapsed().as_secs_f64();
        assert_eq!(format!("{read:?}"), format!("{all:?}"));
    }
    println!(
        "{} files, every line {:.1} s, by their starts {:.1} s",
        files.len(),
        times[0],
        times[1]
    );
}

/// What the first read of every conversation for the index costs, by the parts of it. It prints
/// sums and the slowest ones.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn first_read_cost() {
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let cache = StoreCache::default();
    let listed = super::super::inventory(&root, false, &cache).unwrap();
    let path = databases(&root).unwrap().history.unwrap();
    let conn = open_readonly(&path).unwrap();
    let mut sums: std::collections::BTreeMap<&str, (usize, [f64; 5])> = Default::default();
    let mut each = Vec::new();
    for (id, file) in listed
        .files
        .iter()
        .filter(|(_, file)| !file.paths.is_empty())
    {
        let mut parts = [0.; 5];
        let mut started = std::time::Instant::now();
        let mut lap = |at: usize| {
            parts[at] = started.elapsed().as_secs_f64() * 1000.;
            started = std::time::Instant::now();
        };
        let spans = cache.lineage.spans(&root, id, &file.paths).unwrap();
        lap(0);
        for span in &spans {
            cache.lineage.rest(&conn, span).unwrap();
        }
        lap(1);
        let read = cache.read_spans(&conn, &path, &spans, true).unwrap();
        lap(2);
        cache.log(&spans).unwrap();
        lap(3);
        let summary = crate::service::summary("codex", blank_at(id.clone(), 1, "sample"));
        if let Some((transcript, _)) = &read {
            crate::links::Projection::try_from_history(&summary, &transcript.items).unwrap();
        }
        lap(4);
        let packed = file.paths[0].extension().is_some_and(|ext| ext == "zst");
        let kind = match (file.paths.len(), packed) {
            (1, true) => "one compressed file",
            (1, false) => "one plain file",
            _ => "several files",
        };
        let sum = sums.entry(kind).or_default();
        sum.0 += 1;
        for (sum, part) in sum.1.iter_mut().zip(parts) {
            *sum += part;
        }
        each.push((
            parts.iter().sum::<f64>(),
            kind,
            spans.len(),
            read.is_some(),
            parts,
        ));
    }
    println!("ms for: files, unprepared, items, log, projection");
    for (kind, (count, parts)) in sums {
        println!("{kind} ({count}): {parts:.0?}");
    }
    each.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (sum, kind, spans, known, parts) in each.iter().take(16) {
        println!("  {sum:.0} {kind}, {spans} parts, prepared {known}: {parts:.0?}");
    }
}

/// What one round spends on each of the conversations used last. It prints sizes and times.
#[test]
#[ignore = "reads the Codex folder named by ARCO_PERF_CODEX"]
fn reading_timing() {
    let root = PathBuf::from(std::env::var_os("ARCO_PERF_CODEX").unwrap());
    let path = databases(&root).unwrap().history.unwrap();
    let conn = open_readonly(&path).unwrap();
    for (id, files) in recent(&root, 16) {
        let cache = StoreCache::default();
        let spans = cache.lineage.spans(&root, &id, &files).unwrap();
        let bytes: i64 = spans
            .iter()
            .map(|span| -> i64 {
                conn.query_row(
                    "SELECT coalesce(sum(octet_length(item_json)),0) FROM thread_items
                     WHERE thread_id=?1 AND rollout_ordinal>=?2 AND rollout_ordinal<?3",
                    rusqlite::params![span.file, span.first, span.end],
                    |row| row.get(0),
                )
                .unwrap()
            })
            .sum();
        let read = |for_index| {
            let read = cache.read_spans(&conn, &path, &spans, for_index);
            read.unwrap().unwrap().0
        };
        let whole = median(5, &mut || {
            read(false);
        });
        read(true);
        read(true);
        let reused = median(5, &mut || {
            read(true);
        });
        let transcript = read(true);
        let summary = crate::service::summary("codex", blank_at(id.clone(), 1, "sample"));
        let project = |items: &[ItemDraft]| {
            crate::links::Projection::try_from_history(&summary, items).unwrap()
        };
        let projecting = median(5, &mut || {
            project(&transcript.items);
        });
        let usage = median(5, &mut || {
            cache.log(&spans).unwrap();
        });
        let projection = project(&transcript.items);
        let whole_one = project(&read(false).items);
        let facts = |projection: &crate::links::Projection| {
            let messages = projection.messages.iter();
            let messages: Vec<_> = messages.map(|one| [&one.item_id, &one.text]).collect();
            json!([messages, projection.prompt, projection.calls])
        };
        assert!(facts(&projection) == facts(&whole_one));
        println!(
            "{:6} items, {:7.2} MB, {:4} messages, {:4} calls: whole {whole:7.2}, reused {reused:7.2}, project {projecting:6.2}, usage {usage:5.2} ms",
            transcript.items.len(),
            bytes as f64 / 1e6,
            projection.messages.len(),
            projection.calls.len(),
        );
    }
}

/// The conversations used last, with their files.
pub(super) fn recent(root: &Path, count: usize) -> Vec<(String, Vec<PathBuf>)> {
    let mut listed = super::super::inventory(root, false, &StoreCache::default()).unwrap();
    let state = open_readonly(&databases(root).unwrap().state.unwrap()).unwrap();
    let mut ids = state
        .prepare("SELECT id FROM threads WHERE archived=0 ORDER BY updated_at_ms DESC")
        .unwrap();
    let ids = ids.query_map([], |row| row.get::<_, String>(0)).unwrap();
    let ids = ids.map(rusqlite::Result::unwrap);
    let files = ids.filter_map(|id| Some((id.clone(), listed.files.remove(&id)?.paths)));
    files.take(count).collect()
}
