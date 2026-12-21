use super::*;
use crate::history::tail::TailBatch;
use std::io::{Seek, SeekFrom};

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Cursor {
    header: Option<(arco_proto::ThreadSummary, Option<String>)>,
    offset: u64,
    observed_len: u64,
    stamp: String,
    records: usize,
    identity: String,
    anchor: Vec<u8>,
    meter: RolloutMeter,
    turn_usage: Option<TokenUsage>,
    active_turn: Option<String>,
    latest: Option<i64>,
}

fn identity(meta: &fs::Metadata) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        format!("{}:{}", meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        format!("{:?}", meta.created())
    }
}

fn anchor(file: &mut File, offset: u64) -> std::io::Result<Vec<u8>> {
    let start = offset.saturating_sub(128);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = vec![0; (offset - start) as usize];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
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
        if projected {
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
    let key = identity(&meta);
    let mut c = saved
        .and_then(|s| serde_json::from_str::<Cursor>(&s).ok())
        .unwrap_or_default();
    let replace = c.offset == 0
        || c.identity != key
        || c.offset > meta.len()
        || (c.stamp != mark && meta.len() <= c.observed_len)
        || anchor(&mut file, c.offset).ok().as_ref() != Some(&c.anchor);
    if replace {
        c = Cursor::default();
    }
    file.seek(SeekFrom::Start(c.offset)).map_err(internal)?;
    let start = c.offset;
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
        c.offset += line.len() as u64;
        if let Ok(row) = serde_json::from_slice::<Value>(&line) {
            if c.records == 0
                && (row["type"] != "session_meta"
                    || row["payload"]["id"].as_str() != Some(&thread.native_id)
                    || codex_web_source(&row["payload"]["source"]))
            {
                return Ok(None);
            }
            c.latest = c.latest.max(timestamp(&row["timestamp"]));
            parser.observe(row, &thread.native_id, part, c.records);
            c.records += 1;
        }
        if !replace && c.offset - start >= 512 * 1024 {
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
    let more = !replace && c.offset - start >= 512 * 1024 && c.offset < meta.len();
    let Ok(current) = fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !current.is_file()
        || identity(&current) != key
        || current.len() < meta.len()
        || (current.len() == meta.len() && current.modified().ok() != meta.modified().ok())
    {
        return Ok(None);
    }
    c.observed_len = meta.len();
    c.stamp = mark.clone();
    c.anchor = anchor(&mut file, c.offset).map_err(internal)?;
    c.identity = key;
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
            let source: String = row.get("source").map_err(internal)?;
            let src = serde_json::from_str(&source).unwrap_or(Value::String(source));
            if codex_web_source(&src) {
                return Ok(None);
            }
            let rec = summary_record(row, src, &thread.native_id, Some(path));
            let archived = row.get::<_, bool>("archived").unwrap_or_default();
            raw = format!(
                "{}{archived}{}{raw}{mark}",
                creation_precision(row),
                record_mark(&rec)
            );
            state_record = Some((rec, archived));
        }
    }
    let db_state_missing = state_record.is_none();
    let (mut summary, hint) = match state_record {
        Some((record, archived)) => make_summary(thread, record, archived),
        None if start > 0
            && c.header
                .as_ref()
                .is_some_and(|(s, hint)| hint.is_none() || s.title != "Codex thread") =>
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
        raw.push_str(":task-name");
        summary.updated_at = c
            .latest
            .or(summary.created_at)
            .unwrap_or_else(|| modified_ms(path));
    }
    raw.push_str(":spawn-activity");
    let mut mark = crate::history::native_mark(&raw);
    if more {
        mark.push_str(&format!(":partial:{}", c.offset));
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
