use super::*;
use crate::history::tail::TailBatch;
use std::io::{Seek, SeekFrom};

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Cursor {
    #[serde(default, rename = "task_header_v4")]
    header: Option<(arco_proto::ThreadSummary, Option<String>)>,
    #[serde(flatten)]
    place: ReadPlace,
    records: usize,
    meter: RolloutMeter,
    turn_usage: Option<TokenUsage>,
    active_turn: Option<String>,
    latest: Option<i64>,
}

pub(in crate::history) fn read_tail(
    root: &Path,
    path: &Path,
    thread: &arco_proto::ThreadSummary,
    saved: Option<String>,
) -> Result<Option<TailBatch>> {
    // Native projection and catalogue databases have their own precedence rules.
    let db = databases(root)?;
    if let Some(history) = db.history {
        let conn = open_readonly(&history).map_err(internal)?;
        let projected: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM thread_items WHERE thread_id=?1)",
                [&thread.native_id],
                |r| r.get(0),
            )
            .map_err(internal)?;
        // A child that has completed nothing yet has no items there, only what its parent knew.
        if projected || matches!(reach(&conn, &thread.native_id)?, Reach::Line { .. }) {
            return Ok(None);
        }
    }
    if !valid_rollout(path, &thread.native_id) {
        return Ok(None);
    }
    let Some(mark) = file_mark(path) else {
        return Ok(None);
    };
    let mut file = File::open(path).map_err(internal)?;
    let meta = file.metadata().map_err(internal)?;
    let mut c = saved
        .and_then(|s| serde_json::from_str::<Cursor>(&s).ok())
        .unwrap_or_default();
    let replace = !c.place.holds(&mut file, &meta, &mark);
    if replace {
        c = Cursor::default();
    }
    let start = c.place.offset;
    file.seek(SeekFrom::Start(start)).map_err(internal)?;
    let mut parser = RolloutProjection {
        meter: c.meter,
        turn_usage: c.turn_usage,
        active_turn: c.active_turn,
        ..Default::default()
    };
    let mut reader = BufReader::new((&mut file).take(meta.len() - start));
    let part = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut line = Vec::new();
    loop {
        arco_agent_api::blocking::check()?;
        line.clear();
        reader.read_until(b'\n', &mut line).map_err(internal)?;
        if !line.ends_with(b"\n") {
            break;
        }
        c.place.offset += line.len() as u64;
        if let Ok(row) = serde_json::from_slice::<Value>(&line) {
            if c.records == 0
                && (row["type"] != "session_meta"
                    || row["payload"]["id"].as_str() != Some(&thread.native_id)
                    // It goes on from another file, or begins with what its parent knew.
                    || row["payload"]["history_base"].is_object()
                    || row["payload"]["subagent_history_start_ordinal"].is_i64()
                    || codex_web_source(&row["payload"]["source"]))
            {
                return Ok(None);
            }
            c.latest = c.latest.max(timestamp(&row["timestamp"]));
            parser.observe(row, &thread.native_id, part, c.records);
            c.records += 1;
        }
        if !replace && c.place.offset - start >= 512 * 1024 {
            break;
        }
    }
    drop(reader);
    // Link evidence for tool calls can depend on earlier items. Rebuild the one
    // transcript when a tail changes that evidence.
    if !replace
        && parser
            .items
            .iter()
            .any(|i| matches!(i.kind, ItemKind::ToolCall(_)))
    {
        return read_tail(root, path, thread, None);
    }
    let read = c.place.offset - start;
    let more = !replace && read >= 512 * 1024 && c.place.offset < meta.len();
    let Ok(current) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !current.is_file()
        || identity(&current) != identity(&meta)
        || current.len() < meta.len()
        || (current.len() == meta.len() && current.modified().ok() != meta.modified().ok())
    {
        return Ok(None);
    }
    c.place.record(&mut file, &meta, &mark).map_err(internal)?;
    c.meter = parser.meter;
    c.turn_usage = parser.turn_usage;
    c.active_turn = parser.active_turn;
    let archived = path.starts_with(root.join("archived_sessions"));
    let mut raw = format!("{archived}:{}{mark}{mark}:source", path.display());
    let mut state_record = None;
    if let Some(state_path) = db.state {
        let conn = open_readonly(&state_path).map_err(internal)?;
        let mut query = conn
            .prepare("SELECT * FROM threads WHERE id=?1")
            .map_err(internal)?;
        let mut rows = query.query([&thread.native_id]).map_err(internal)?;
        if let Some(row) = rows.next().map_err(internal)? {
            let state = state_row(row, &thread.native_id, Some(path), 0)?;
            let Some((record, row_mark)) = state.listed else {
                return Ok(None);
            };
            raw = format!("{row_mark}{raw}{mark}");
            state_record = Some((record, state.archived));
        }
    }
    append_rollout_mark(&mut raw, state_record.as_ref().map(|(r, _)| r));
    let db_state_missing = state_record.is_none();
    let (mut summary, hint) = match state_record {
        Some((record, archived)) => make_summary(thread, record, archived),
        None if start > 0
            && c.header
                .as_ref()
                .is_some_and(|(s, _)| s.title != "Codex thread") =>
        {
            c.header.clone().unwrap()
        }
        None => {
            let Some(mut record) = rollout_header(path, thread.native_id.clone())? else {
                return Ok(None);
            };
            record.updated_at = c
                .latest
                .or(record.created_at)
                .unwrap_or_else(|| modified_ms(path));
            let value = make_summary(thread, record.classify("codex"), archived);
            if c.records >= 64 {
                c.header = Some(value.clone());
            }
            value
        }
    };
    if db_state_missing {
        if hint.is_none() && thread.title != "Codex thread" && !thread.title.trim().is_empty() {
            summary.title.clone_from(&thread.title);
        }
        summary.updated_at = c
            .latest
            .or(summary.created_at)
            .unwrap_or_else(|| modified_ms(path));
    }
    let mut mark = crate::history::native_mark(&raw);
    if more {
        mark.push_str(&format!(":partial:{}", c.place.offset));
    }
    Ok(Some(TailBatch {
        cursor: serde_json::to_string(&c).map_err(internal)?,
        mark,
        replace,
        more,
        summary,
        hint,
        usage: c.meter.usage,
        projection: crate::links::Projection::try_from_history(thread, &parser.items)?,
    }))
}

fn make_summary(
    thread: &arco_proto::ThreadSummary,
    record: SessionRecord,
    archived: bool,
) -> (arco_proto::ThreadSummary, Option<String>) {
    let hint = record.parent_native_id.as_ref().map(|id| {
        if id.contains(':') {
            id.clone()
        } else {
            format!("{}:{id}", thread.agent_id)
        }
    });
    let mut summary = crate::service::summary(&thread.agent_id, record);
    summary.archived = archived;
    (summary, hint)
}
