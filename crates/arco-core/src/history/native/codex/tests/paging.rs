use super::*;

/// What opening a conversation reads, and the page before that. It prints sizes and times.
#[test]
#[ignore = "requires an explicit local history directory"]
fn local_page_timings() {
    let root = PathBuf::from(std::env::var_os("ARCO_BENCH_CODEX_HOME").expect("history root"));
    let cache = ProjectionCache::default();
    let store = StoreCache::default();
    let mut rows = [Vec::new(), Vec::new()];
    let count = std::env::var("ARCO_BENCH_COUNT").map_or(80, |count| count.parse().unwrap());
    for (id, files) in super::resume::recent(&root, count) {
        let page = |before, limit| {
            let start = std::time::Instant::now();
            let page = cache.page(&root, (&id, true), &files, &store, (before, limit), true);
            let page = page.unwrap().unwrap();
            (start.elapsed().as_secs_f64() * 1000., page)
        };
        let (first, latest) = page(u64::MAX, 50);
        if latest.items.is_empty() {
            continue;
        }
        let (hot, _) = page(u64::MAX, 50);
        let (older, earlier) = if latest.has_more {
            page(latest.items[0].ordinal, 200)
        } else {
            (0., latest.clone())
        };
        let bytes = |page: &ThreadItemsResult| serde_json::to_vec(page).unwrap().len() as f64 / 1e3;
        let spans = store.lineage.spans(&root, &id, &files).unwrap();
        let of_child = spans.iter().any(|span| span.of_child);
        let row = [first, hot, older, bytes(&latest), bytes(&earlier)];
        rows[usize::from(of_child)].push(row);
    }
    let names = [
        "first ms",
        "again ms",
        "earlier ms",
        "first KB",
        "earlier KB",
    ];
    for (rows, whose) in rows.iter().zip(["conversations", "children"]) {
        for (at, name) in names.into_iter().enumerate() {
            let mut values: Vec<_> = rows.iter().map(|row| row[at]).collect();
            values.sort_by(f64::total_cmp);
            let at = |part: usize| values.get((values.len() - 1) * part / 100).unwrap();
            if !values.is_empty() {
                println!(
                    "{} {whose}, {name}: median {:.2}, p90 {:.2}, max {:.2}",
                    values.len(),
                    at(50),
                    at(90),
                    at(100)
                );
            }
        }
    }
}

/// The first page of a conversation in two ways, one after the other and in turns: as it is, and
/// as it was when it left out the calls of MCP tools and knew only one file. Prints where the time
/// goes, in milliseconds.
#[test]
#[ignore = "requires an explicit local history directory"]
fn page_against_before() {
    let root = PathBuf::from(std::env::var_os("ARCO_BENCH_CODEX_HOME").expect("history root"));
    let path = databases(&root).unwrap().history.unwrap();
    let conversations = super::resume::recent(&root, 80);
    let time = std::time::Instant::now;
    let ms = |at: std::time::Instant| at.elapsed().as_secs_f64() * 1000.;
    let before = |conn: &Connection, id: &str| {
        let mut stmt = conn
            .prepare_cached(
                "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms), completed_at_ms,
                    rollout_ordinal, item_type FROM thread_items
                 WHERE thread_id=?1 AND rollout_ordinal>=0 AND rollout_ordinal<?2
                   AND coalesce(item_type,'') NOT IN ('mcpToolCall','webSearch','plan','sleep',
                    'hookPrompt','contextCompaction','functionCallOutput')
                   AND typeof(item_json)='text' ORDER BY rollout_ordinal DESC",
            )
            .unwrap();
        let mut rows = stmt.query(rusqlite::params![id, i64::MAX]).unwrap();
        let mut count = 0;
        while count < 51
            && let Some(row) = rows.next().unwrap()
        {
            count += usize::from(projection_item(row, true).unwrap().is_some());
        }
    };
    let names = [
        "before",
        "now",
        "head",
        "files",
        "transaction",
        "rest",
        "select",
        "rows",
        "starts",
        "decode",
        "ends",
    ];
    let mut all: Vec<Vec<f64>> = vec![Vec::new(); names.len()];
    for round in 0..3 {
        let conns = [open_readonly(&path).unwrap(), open_readonly(&path).unwrap()];
        for (n, (id, files)) in conversations.iter().enumerate() {
            // Each conversation is new to both, as when the user opens it.
            let store = StoreCache::default();
            let mut sample = vec![0.; names.len()];
            for way in [(n + round) % 2, (n + round + 1) % 2] {
                let at = time();
                if way == 0 {
                    before(&conns[0], id);
                } else {
                    let spans = store.lineage.whole(&conns[1], id, files);
                    let spans =
                        spans.unwrap_or_else(|| store.lineage.spans(&root, id, files).unwrap());
                    let place = (u64::MAX, 50);
                    let read =
                        read_page(&conns[1], Some(&root), &store.lineage, &spans, place, true);
                    std::hint::black_box(read.unwrap());
                }
                sample[way] = ms(at);
            }
            if round == 0 {
                continue;
            }
            // The same once more, step by step. The pages of the database are there by now.
            let conn = &conns[1];
            let at = time();
            let spans = StoreCache::default()
                .lineage
                .spans(&root, id, files)
                .unwrap();
            sample[2] = ms(at);
            let at = time();
            store.lineage.spans(&root, id, files).unwrap();
            sample[3] = ms(at);
            let span = spans.last().unwrap();
            let at = time();
            drop(conn.unchecked_transaction().unwrap());
            sample[4] = ms(at);
            let at = time();
            store.lineage.rest(conn, span).unwrap();
            sample[5] = ms(at);
            let at = time();
            let mut stmt = select_items(conn, Payload::Starts).unwrap();
            sample[6] = ms(at);
            let mut rows = stmt.query(rusqlite::params![span.file, span.first, span.end]);
            let rows = rows.as_mut().unwrap();
            let mut starts = Starts::new(conn, Some(&root), span);
            let (mut count, mut first) = (0, span.first);
            while count < 51 {
                let at = time();
                let Some(row) = rows.next().unwrap() else {
                    break;
                };
                let left_out = row.get_ref(0).unwrap() == rusqlite::types::ValueRef::Null;
                sample[7] += ms(at);
                let at = time();
                count += usize::from(starts.item(row, true).unwrap().is_some());
                sample[if left_out { 8 } else { 9 }] += ms(at);
                first = row.get(4).unwrap();
            }
            let at = time();
            turn_ends(conn, span, (first, span.end), &[]).unwrap();
            sample[10] = ms(at);
            for (all, one) in all.iter_mut().zip(sample) {
                all.push(one);
            }
        }
    }
    for (name, values) in names.iter().zip(&mut all) {
        values.sort_by(f64::total_cmp);
        let at = |part: usize| values[(values.len() - 1) * part / 100];
        println!(
            "{name:12} median {:.3}, p90 {:.3}, max {:.3}",
            at(50),
            at(90),
            at(100)
        );
    }
}

#[test]
fn typed_rows_match_the_compatibility_decoder_and_preserve_deferred_output() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_type TEXT,
          item_json TEXT, turn_id TEXT, started_at_ms INTEGER, created_at_ms INTEGER,
          completed_at_ms INTEGER, PRIMARY KEY(thread_id,rollout_ordinal))",
    )
    .unwrap();
    let rows = [
        json!({"id":"a","type":"agentMessage","text":"代码".repeat(5024)}),
        json!({"id":"b","type":"reasoning","summary":["first","second"]}),
        json!({"id":"c","type":"reasoning","summary":["text",false,null]}),
        json!({"id":"d","type":"commandExecution","status":"completed","command":"test",
            "tool":"tool","cwd":"C:/my folder","prompt":{"k":"q"},"aggregatedOutput":"a\n\nb","exitCode":0}),
        json!({"id":"e","type":"commandExecution","status":"inProgress","aggregatedOutput":"x".repeat(12000)}),
        json!({"id":"f","type":"commandExecution","status":"failed","aggregatedOutput":"x".repeat(12000)}),
        json!({"id":"g","type":"commandExecution","aggregatedOutput":"x\n".repeat(7000)}),
        json!({"id":"h","type":"commandExecution","aggregatedOutput":"  ","exitCode":0}),
        json!({"id":"i","type":"commandExecution","aggregatedOutput":null,"exitCode":2147483648i64}),
        json!({"id":"j","type":"agentMessage","text":"wrong hint"}),
    ];
    for (n, raw) in rows.into_iter().enumerate() {
        let hint = if n == 9 {
            "reasoning"
        } else {
            raw["type"].as_str().unwrap()
        };
        conn.execute(
            "INSERT INTO thread_items VALUES('t',?1,?2,?3,'turn',NULL,3,5)",
            (n, hint, raw.to_string()),
        )
        .unwrap();
        let mut reference = raw;
        reference["completedAtMs"] = json!(5);
        let expected = projected_item(reference, Some(3), Some("turn".into()), true).unwrap();
        let full = read_projection_page(&conn, "t", u64::MAX, 1, false).unwrap();
        assert_eq!(full.items[0].kind, expected.kind);
        let short = read_projection_page(&conn, "t", u64::MAX, 1, true).unwrap();
        assert_eq!(
            short.items[0],
            crate::transcript::page::page_item(&full.items[0])
        );
    }
}

/// Of a long step only the start is read. That must show what reading all of it shows.
#[test]
fn a_long_step_shows_from_its_start_what_it_shows_in_full() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_type TEXT,
          item_json TEXT, turn_id TEXT, started_at_ms INTEGER, created_at_ms INTEGER,
          completed_at_ms INTEGER, PRIMARY KEY(thread_id,rollout_ordinal))",
    )
    .unwrap();
    let call = |id: &str, status: &str, arguments: &str, result: &str| {
        let result = json!({"content":[{"type":"text","text":result}]});
        format!(
            r#"{{"type":"mcpToolCall","id":"{id}","server":"files","tool":"read","status":"{status}","arguments":{arguments},"appContext":null,"result":{result},"error":null}}"#
        )
    };
    let run = |id: &str, status: &str, command: &str, output: &str, code: i32| {
        let (command, output) = (json!(command), json!(output));
        format!(
            r#"{{"type":"commandExecution","id":"{id}","command":{command},"cwd":"C:\\a","status":"{status}","commandActions":[],"aggregatedOutput":{output},"exitCode":{code}}}"#
        )
    };
    let long = "长 text \" with a line\n".repeat(2000);
    let script = "echo a; ".repeat(1500);
    let rows = [
        call("short", "completed", r#"{"path":"a.txt"}"#, "a few words"),
        call("long", "completed", r#"{"path":"a.txt"}"#, &long),
        call("failed", "failed", "null", &long),
        call(
            "much-to-do",
            "completed",
            &json!({"text":script}).to_string(),
            &long,
        ),
        run("short-run", "completed", "ls", "a.txt", 0),
        run("long-run", "completed", "ls -R", &long, 0),
        // The exit code stands behind the output.
        run("failed-run", "failed", "ls -R", &long, 2),
        run("script", "completed", &script, &long, 0),
        run("long-script", "completed", &script.repeat(4), &long, 0),
        // An older order of the fields, and no field that is known.
        json!({"aggregatedOutput":long,"command":"ls","id":"sorted","status":"completed",
            "exitCode":0,"type":"commandExecution"})
        .to_string(),
        format!(
            r#"{{"type":"commandExecution","aggregatedOutput":{}}}"#,
            json!(long)
        ),
    ];
    let count = rows.len();
    for (n, raw) in rows.iter().enumerate() {
        let kind = if raw.contains("mcpToolCall") {
            "mcpToolCall"
        } else {
            "commandExecution"
        };
        conn.execute(
            "INSERT INTO thread_items VALUES('t',?1,?2,?3,'turn',NULL,3,5)",
            (n, kind, raw),
        )
        .unwrap();
    }
    let read = |defer| {
        let page = read_projection_page(&conn, "t", u64::MAX, 50, defer);
        page.unwrap().items
    };
    let (full, short) = (read(false), read(true));
    assert_eq!(
        (full.len(), short.len()),
        (count - 1, count - 1),
        "the last has no id"
    );
    let mut left_out = Vec::new();
    for (full, short) in full.iter().zip(&short) {
        assert_eq!(
            *short,
            crate::transcript::page::page_item(full),
            "{}",
            full.id
        );
        let ItemKind::ToolCall(tool) = &short.kind else {
            panic!()
        };
        if matches!(
            &tool.content[..],
            [ToolContent::Terminal {
                output_deferred: Some(true),
                ..
            }]
        ) {
            left_out.push(short.id.as_str());
        }
    }
    let short = ["short", "short-run"];
    assert_eq!(left_out.len(), count - 1 - short.len(), "{left_out:?}");
}

#[test]
fn typed_page_preserves_sparse_untyped_rows_and_lookahead() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_type TEXT,
          item_json, turn_id TEXT, started_at_ms INTEGER, created_at_ms INTEGER,
          completed_at_ms INTEGER, PRIMARY KEY(thread_id, rollout_ordinal))",
    )
    .unwrap();
    for (n, kind) in [(1, None), (7, Some("")), (20, Some("agentMessage"))] {
        conn.execute(
            "INSERT INTO thread_items VALUES('a',?1,?2,?3,NULL,NULL,NULL,NULL)",
            (
                n,
                kind,
                json!({"id":n.to_string(),"type":"agentMessage","text":"hello"}).to_string(),
            ),
        )
        .unwrap();
    }
    // Unsupported rows must not even ask SQLite to convert the payload to text.
    conn.execute_batch(
        "INSERT INTO thread_items VALUES('a',22,'imageGeneration',zeroblob(65536),NULL,NULL,NULL,NULL);
         INSERT INTO thread_items VALUES('a',4,'mcpToolCall',zeroblob(1),NULL,NULL,NULL,NULL);",
    ).unwrap();
    let latest = read_projection_page(&conn, "a", u64::MAX, 2, true).unwrap();
    assert_eq!(
        latest.items.iter().map(|i| i.ordinal).collect::<Vec<_>>(),
        [8, 21]
    );
    assert!(latest.has_more);
    let previous = read_projection_page(&conn, "a", 8, 1, false).unwrap();
    assert_eq!(previous.items[0].ordinal, 2);
    assert!(!previous.has_more);
}

#[test]
#[ignore = "Windows page read timings on a synthetic 69 MiB database"]
fn projection_first_page_cost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("thread_history_1.sqlite");
    seed_large_projection(&path);
    let bytes = std::fs::metadata(&path).unwrap().len();
    for _ in 0..4 {
        let conn = open_readonly(&path).unwrap();
        let start = std::time::Instant::now();
        let page = read_projection_page(&conn, "a", u64::MAX, 50, true).unwrap();
        let us = start.elapsed().as_micros();
        assert_eq!(page.items.len(), 50);
        assert!(page.has_more);
        // One of them is a call whose result has a megabyte.
        assert!(serde_json::to_vec(&page).unwrap().len() < 64 * 1024);
        println!("projection bytes={bytes} us={us}");
    }
}

fn seed_large_projection(path: &std::path::Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE thread_items(thread_id TEXT, rollout_ordinal INTEGER, item_type TEXT,
          item_json TEXT, turn_id TEXT, started_at_ms INTEGER, created_at_ms INTEGER,
          completed_at_ms INTEGER, PRIMARY KEY(thread_id, rollout_ordinal)); BEGIN",
    )
    .unwrap();
    let text = "x".repeat(1024 * 1024);
    let big = json!({"id":"tool","type":"mcpToolCall","status":"completed",
        "result":{"content":[{"type":"text","text":text}]}});
    let big = big.to_string();
    let mut insert = conn
        .prepare("INSERT INTO thread_items VALUES ('a',?1,?2,?3,NULL,NULL,NULL,NULL)")
        .unwrap();
    for n in 0..3450 {
        if n % 50 == 49 {
            insert.execute((n, "mcpToolCall", &big)).unwrap();
        } else {
            let msg = json!({"type":"agentMessage","id":n.to_string(),"text":"Plain answer"});
            insert
                .execute((n, "agentMessage", msg.to_string()))
                .unwrap();
        }
    }
    conn.execute_batch("COMMIT").unwrap();
}

#[test]
fn generated_images_keep_sparse_ordinals_without_transmitting_base64_for_saved_files() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE thread_items(thread_id TEXT,rollout_ordinal INTEGER,item_type TEXT,item_json TEXT,turn_id TEXT,started_at_ms INTEGER,created_at_ms INTEGER,completed_at_ms INTEGER,PRIMARY KEY(thread_id,rollout_ordinal))").unwrap();
    for n in 1..=12 {
        let path = format!("C:/generated/test-{n}.png");
        let raw = if n % 2 == 0 {
            json!({"id":format!("img{n}"),"type":"imageGeneration","status":"completed","result":"A".repeat(134000),"savedPath":path})
        } else {
            json!({"id":format!("view{n}"),"type":"imageView","path":path})
        };
        db.execute(
            "INSERT INTO thread_items VALUES ('thread',?1,?2,?3,'turn',NULL,NULL,NULL)",
            (10 * n, raw["type"].as_str().unwrap(), raw.to_string()),
        )
        .unwrap();
    }
    let latest = read_projection_page(&db, "thread", u64::MAX, 6, true).unwrap();
    assert_eq!(latest.items.len(), 6);
    assert!(latest.has_more);
    assert_eq!(latest.items[0].ordinal, 71);
    assert!(serde_json::to_vec(&latest).unwrap().len() < 4096);
    let earlier = read_projection_page(&db, "thread", 71, 6, true).unwrap();
    assert_eq!(earlier.items.len(), 6);
    assert!(!earlier.has_more);
    assert_eq!(read_projection(&db, "thread").unwrap().items.len(), 12);
    for (idx, item) in earlier.items.iter().chain(&latest.items).enumerate() {
        let ItemKind::ToolCall(tool) = &item.kind else {
            panic!()
        };
        assert_eq!(
            tool.locations[0].path,
            format!("C:/generated/test-{}.png", idx + 1)
        );
        assert!(tool.content.is_empty() && tool.output.is_none());
    }
}
