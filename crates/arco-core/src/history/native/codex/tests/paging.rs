use super::*;

/// Opt-in, using the same no-write VFS as the desktop. Print timings only.
#[test]
#[ignore = "requires an explicit local history directory"]
fn local_page_timings() {
    use std::time::Instant;
    let root = PathBuf::from(std::env::var_os("ARCO_BENCH_CODEX_HOME").expect("history root"));
    let paths = databases(&root).unwrap();
    let state = open_readonly(&paths.state.unwrap()).unwrap();
    let conn = open_readonly(&paths.history.unwrap()).unwrap();
    let ids = state
        .prepare("SELECT id FROM threads WHERE archived=0 ORDER BY updated_at_ms DESC LIMIT 80")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    let cache = ProjectionCache::default();
    let mut n = 0;
    for id in ids {
        let start = Instant::now();
        let Some(page) = cache.page(&root, &id, u64::MAX, 50, true).unwrap() else {
            continue;
        };
        let first = start.elapsed().as_micros();
        if page.items.is_empty() {
            continue;
        }
        let start = Instant::now();
        let hit = cache.page(&root, &id, u64::MAX, 50, true).unwrap().unwrap();
        let hot = start.elapsed().as_micros();
        let start = Instant::now();
        let check = read_projection_page(&conn, &id, u64::MAX, 50, true).unwrap();
        let decode = start.elapsed().as_micros();
        let start = Instant::now();
        std::hint::black_box(page.clone());
        let copy = start.elapsed().as_micros();
        let bytes = serde_json::to_vec(&page).unwrap();
        if bytes != serde_json::to_vec(&check).unwrap()
            || bytes != serde_json::to_vec(&hit).unwrap()
        {
            continue;
        } // Live writer changed this page.
        let older = if page.has_more {
            let before = page.items[0].ordinal;
            let start = Instant::now();
            let _ = read_projection_page(&conn, &id, before, 200, true).unwrap();
            start.elapsed().as_micros()
        } else {
            0
        };
        println!(
            "PAGE {} {first} {hot} {decode} {copy} {older}",
            page.items.len()
        );
        n += 1;
        if n == 40 {
            break;
        }
    }
    assert!(n > 0);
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
#[ignore = "paired Windows page read timings on a synthetic 69 MiB database"]
fn projection_first_page_cost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("thread_history_1.sqlite");
    seed_large_projection(&path);
    let bytes = std::fs::metadata(&path).unwrap().len();
    let mut baseline = None;
    for filtered in [false, true, true, false] {
        let conn = open_readonly(&path).unwrap();
        let start = std::time::Instant::now();
        let page = if filtered {
            read_projection_page(&conn, "a", u64::MAX, 50, true).unwrap()
        } else {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT item_json, turn_id, coalesce(started_at_ms,created_at_ms),
                 completed_at_ms, rollout_ordinal FROM thread_items
                 WHERE thread_id=?1 AND rollout_ordinal>=0 AND rollout_ordinal<?2
                 ORDER BY rollout_ordinal DESC",
                )
                .unwrap();
            decode_page(&mut stmt, "a", u64::MAX, 50, true).unwrap()
        };
        let us = start.elapsed().as_micros();
        assert_eq!(page.items.len(), 50);
        assert!(page.has_more);
        let body = serde_json::to_vec(&page).unwrap();
        assert_eq!(baseline.get_or_insert_with(|| body.clone()), &body);
        println!("projection bytes={bytes} filtered={filtered} us={us}");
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
    let big = json!({"id":"tool","type":"mcpToolCall","result":"x".repeat(1024*1024)}).to_string();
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
