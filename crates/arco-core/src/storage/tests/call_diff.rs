use super::*;
use crate::storage::relationships::{FULL_CALLS, stored_call_rows};

fn call(id: usize, child: usize, start: i64) -> Call {
    serde_json::from_value(serde_json::json!({
        "id":format!("job{id}"),"ids":[format!("batch-{child}")],
        "targets":[],"command":"pwsh worker.ps1","cwd":"/project",
        "start":start,"end":null,"launch":true
    }))
    .unwrap()
}

fn write(
    index: &Index,
    parent: &ThreadSummary,
    projection: &Projection,
    full: bool,
) -> (Vec<ThreadSummary>, Duration) {
    FULL_CALLS.set(full);
    let now = Instant::now();
    let mut changes = index
        .index(parent, Some("native"), projection, &parent.title)
        .unwrap();
    let elapsed = now.elapsed();
    FULL_CALLS.set(false);
    changes.upserted.sort_by(|a, b| a.id.cmp(&b.id));
    (changes.upserted, elapsed)
}

fn compare(
    indexes: &[Index; 2],
    parent: &ThreadSummary,
    projection: &Projection,
    step: usize,
) -> [Duration; 2] {
    let mut results = [vec![], vec![]];
    let mut elapsed = [Duration::ZERO; 2];
    for i in [step % 2, 1 - step % 2] {
        (results[i], elapsed[i]) = write(&indexes[i], parent, projection, i == 0);
    }
    assert_eq!(results[0], results[1], "step {step}");
    let rows = |i: usize| stored_call_rows(&indexes[i].0.lock().unwrap(), &parent.id).unwrap();
    assert_eq!(rows(0), rows(1));
    assert_eq!(
        indexes[0].children(&parent.id).unwrap(),
        indexes[1].children(&parent.id).unwrap(),
        "step {step}"
    );
    elapsed
}

#[test]
fn changed_evidence_matches_full_reconciliation() {
    let indexes = [Index::temporary(), Index::temporary()];
    let parent = batch_thread(0);
    for n in 1..=12 {
        let mut child = batch_thread(n);
        child.created_at = Some(1000 + n as i64 * 1000);
        child.source = if n % 3 == 0 {
            ThreadSource::Cli
        } else {
            ThreadSource::Exec
        };
        child.cwd = Some("/project".into());
        let hint = (n % 5 == 0).then_some(parent.id.as_str());
        for index in &indexes {
            index
                .mark(
                    &child,
                    hint,
                    if n % 4 == 0 { "seconds:old" } else { "precise" },
                    &child.title,
                )
                .unwrap();
        }
    }
    let mut projection = Projection::default();
    let mut previous = vec![];
    let mut seed = 4711u32;
    for step in 0..192 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let child = 1 + (seed as usize >> 8) % 12;
        let at = seed as usize % projection.calls.len().max(1);
        let before = projection.calls.clone();
        let start = 1000 + ((seed >> 16) % 13) as i64 * 1000 + 500;
        if projection.calls.is_empty() {
            projection.calls.push(call(step, child, start));
        } else {
            match seed % 9 {
                0 | 1 => projection.calls.push(call(step, child, start)),
                2 => {
                    projection.calls.remove(at);
                }
                3 => projection.calls[at].start = Some(start),
                4 => {
                    projection.calls[at].targets =
                        vec![if seed & 16 == 0 { "codex" } else { "pi" }.into()]
                }
                5 => projection.calls[at].ids = vec![format!("batch-{child}"); 2],
                6 => projection.calls = std::mem::take(&mut previous),
                7 => projection.calls[at].ids = vec![format!("codex:batch-{child}")],
                _ => {
                    let mut json = serde_json::to_value(&projection.calls[at]).unwrap();
                    json["end"] = serde_json::json!(start + 2000);
                    projection.calls[at] = serde_json::from_value(json).unwrap();
                }
            }
        }
        previous = before;
        compare(&indexes, &parent, &projection, step);
    }
}

#[test]
#[ignore = "release comparison of growing tool evidence"]
fn history_call_times() {
    let root = tempfile::tempdir().unwrap();
    let indexes = ["full", "diff"].map(|name| {
        let path = root.path().join(name);
        fs::create_dir(&path).unwrap();
        Index::open(&path).unwrap()
    });
    let parent = batch_thread(0);
    let mut projection = Projection::default();
    for i in 0..1087 {
        let mut row = serde_json::to_value(call(i, i, 1000 + i as i64)).unwrap();
        row["command"] = serde_json::json!("q".repeat(2400));
        if i >= 155 {
            row["ids"] = serde_json::json!([]);
        }
        projection.calls.push(serde_json::from_value(row).unwrap());
    }
    compare(&indexes, &parent, &projection, 0);
    for i in 1..=8 {
        projection.calls.push(call(1087 + i, 1, i as i64));
        let t = compare(&indexes, &parent, &projection, i);
        eprintln!("history calls full/diff {t:?}");
    }
}
