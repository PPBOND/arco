use super::*;

pub(super) fn capture_claude(
    source: &Path,
    root: &Path,
    origins: &BTreeSet<String>,
    expected: &mut Expectations,
) -> Outcome<()> {
    let mut paths = files(source, 2);
    paths.retain(|path| extension(path, "jsonl") && bounded(path));
    order_recent(&mut paths);
    let mut counts = BTreeMap::new();
    for path in paths.into_iter().take(512) {
        let Some(id) = path
            .file_stem()
            .and_then(|id| id.to_str())
            .filter(|id| id.len() == 36)
        else {
            continue;
        };
        let key = format!("claude:{id}");
        let Some((label, thread_source, internal, latest)) =
            claude_case(&path, origins.contains(&key))?
        else {
            continue;
        };
        let count = counts.entry(label).or_insert(0);
        if *count >= 2 {
            continue;
        }
        *count += 1;
        let destination = root
            .join("claude/projects")
            .join(path.strip_prefix(source)?);
        copy(&path, &destination)?;
        let session = path.with_extension("");
        for sidechain in files(&session.join("subagents"), 1)
            .into_iter()
            .filter(|path| extension(path, "jsonl") && bounded(path))
            .take(MAX_FILES_PER_SESSION)
        {
            copy(
                &sidechain,
                &destination
                    .with_extension("")
                    .join(sidechain.strip_prefix(&session)?),
            )?;
        }
        let mut checks = json!({"source":thread_source,"internal":internal,"activityTime":latest,"indexed":true});
        if thread_source == "desktop" || thread_source == "arco" {
            checks["parent"] = Value::Null;
            checks["defaultRoot"] = json!(true);
        }
        if thread_source == "arco" {
            expected.created_in_arco.insert(key.clone());
        }
        add(expected, key, format!("Claude {label} {count}"), checks);
    }
    Ok(())
}

fn claude_case(
    path: &Path,
    created: bool,
) -> Outcome<Option<(&'static str, &'static str, bool, i64)>> {
    let mut origin = None;
    let mut latest = None;
    let mut tools_after = false;
    let mut derived_after = false;
    for row in json_rows(path)? {
        if let Some(timestamp) = time(&row["timestamp"]) {
            latest = latest.max(Some(timestamp));
            tools_after = false;
            derived_after = false;
        }
        match row["type"].as_str() {
            Some("tools-used") => tools_after = true,
            Some("derived-from") => derived_after = true,
            Some("user" | "assistant") if row["isSidechain"] != true && origin.is_none() => {
                origin = row["entrypoint"].as_str().map(str::to_owned);
            }
            _ => {}
        }
    }
    let (label, thread_source, internal) = match origin.as_deref() {
        Some("sdk-cli") if created => ("Arco sdk-cli", "arco", false),
        Some("sdk-cli") => ("native sdk-cli", "exec", true),
        Some("claude-desktop") if tools_after && derived_after => {
            ("desktop trailing tool and lineage rows", "desktop", false)
        }
        Some("claude-desktop") if tools_after => ("desktop trailing tool rows", "desktop", false),
        _ => return Ok(None),
    };
    let Some(latest) = latest else {
        return Ok(None);
    };
    Ok(Some((label, thread_source, internal, latest)))
}

pub(super) fn newest_db(root: &Path, prefix: &str) -> Option<PathBuf> {
    files(root, 1)
        .into_iter()
        .filter_map(|path| {
            let version = path
                .file_name()?
                .to_str()?
                .strip_prefix(prefix)?
                .strip_suffix(".sqlite")?
                .parse::<u64>()
                .ok()?;
            Some((version, path))
        })
        .max()
        .map(|(_, path)| path)
}

pub(super) fn capture_codex(
    source: &Path,
    root: &Path,
    origins: &BTreeSet<String>,
    delegation: Option<&Delegation>,
    expected: &mut Expectations,
) -> Outcome<()> {
    let Some(path) = newest_db(source, "state_") else {
        return Ok(());
    };
    let source_db = open_readonly(&path)?;
    let input = source_db.unchecked_transaction()?;
    let output_root = root.join("codex");
    fs::create_dir_all(&output_root)?;
    let output = Connection::open(output_root.join(path.file_name().unwrap()))?;
    let rollouts = rollout_files(source);
    let mut query = input.prepare("SELECT id, source, originator, updated_at, archived, created_at FROM threads ORDER BY updated_at DESC LIMIT 512")?;
    let mut rows = query.query([])?;
    let mut counts = BTreeMap::new();
    let mut capture = CodexCapture {
        input: &input,
        output: &output,
        output_root: &output_root,
        source,
        expected,
        origins,
        delegation,
        rollouts,
    };
    while let Some(row) = rows.next()? {
        capture.row(row, &mut counts)?;
    }
    Ok(())
}

fn rollout_files(source: &Path) -> BTreeMap<String, Vec<PathBuf>> {
    let mut rollouts: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for folder in ["sessions", "archived_sessions"] {
        for rollout in files(&source.join(folder), 5) {
            let Some(id) = rollout
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix("rollout-")?.get(20..56))
            else {
                continue;
            };
            rollouts.entry(id.to_owned()).or_default().push(rollout);
        }
    }
    rollouts
}

struct CodexCapture<'a> {
    input: &'a Connection,
    output: &'a Connection,
    output_root: &'a Path,
    source: &'a Path,
    expected: &'a mut Expectations,
    origins: &'a BTreeSet<String>,
    delegation: Option<&'a Delegation>,
    rollouts: BTreeMap<String, Vec<PathBuf>>,
}

impl CodexCapture<'_> {
    fn row(
        &mut self,
        row: &rusqlite::Row<'_>,
        counts: &mut BTreeMap<&'static str, usize>,
    ) -> Outcome<()> {
        let origins = self.origins;
        let delegation = self.delegation;
        let id: String = row.get(0)?;
        let raw: String = row.get(1)?;
        let _origin: String = row.get(2)?;
        let timestamp: i64 = row.get(3)?;
        let archived: bool = row.get(4)?;
        let created: i64 = row.get(5)?;
        let source_label = raw.trim_matches('"');
        let key = format!("codex:{id}");
        let launch = delegation.and_then(|delegation| delegation.without_printed_id(&id, created));
        let Some((label, internal)) =
            Self::classify(source_label, launch.is_some(), origins.contains(&key))
        else {
            return Ok(());
        };
        let count = counts.entry(label).or_insert(0);
        if *count >= RECENT {
            return Ok(());
        }
        let parts = self.rollouts.get(&id);
        if label != "cloud stub"
            && parts.is_none_or(|paths| {
                paths.len() > MAX_FILES_PER_SESSION || paths.iter().any(|path| !bounded(path))
            })
        {
            return Ok(());
        }
        *count += 1;
        self.copy_thread(&id, parts)?;
        if label == "cloud stub" {
            self.expect_absent(key, label, *count);
            return Ok(());
        }
        let mut checks = self.checks(&id, source_label, internal, timestamp, parts)?;
        if let (Some(delegation), Some(launch)) = (delegation, launch)
            && label == "background exec without printed ID"
        {
            expect_parent(&mut checks, delegation, launch, "heuristic");
        }
        if origins.contains(&key) {
            self.expected.created_in_arco.insert(key.clone());
            checks["source"] = json!("arco");
        }
        if internal {
            checks["defaultRoot"] = json!(false);
        } else if !archived {
            checks["defaultRoot"] = json!(true);
        }
        add(self.expected, key, format!("Codex {label} {count}"), checks);
        Ok(())
    }

    fn expect_absent(&mut self, key: String, label: &str, count: usize) {
        self.expected.threads.insert(
            key,
            Expected {
                case: format!("Codex {label} {count}"),
                absent: true,
                checks: BTreeMap::new(),
            },
        );
    }

    fn classify(source: &str, delegated: bool, created: bool) -> Option<(&'static str, bool)> {
        Some(match source {
            "exec" if delegated && !created => ("background exec without printed ID", true),
            "exec" if !created => ("exec rollout", true),
            "cli" => ("interactive rollout", false),
            "chatgpt" | "cloud" => ("cloud stub", false),
            _ => return None,
        })
    }

    fn copy_thread(&self, id: &str, parts: Option<&Vec<PathBuf>>) -> Outcome<()> {
        copy_table(
            self.input,
            self.output,
            "threads",
            "SELECT * FROM threads WHERE id=?1",
            &[id],
        )?;
        self.output
            .execute("UPDATE threads SET rollout_path='' WHERE id=?1", [id])?;
        for part in parts.into_iter().flatten() {
            copy(
                part,
                &self.output_root.join(part.strip_prefix(self.source)?),
            )?;
        }
        Ok(())
    }

    fn checks(
        &self,
        id: &str,
        source_label: &str,
        internal: bool,
        timestamp: i64,
        parts: Option<&Vec<PathBuf>>,
    ) -> Outcome<Value> {
        let updated = self
            .input
            .query_row(
                "SELECT updated_at_ms FROM threads WHERE id=?1",
                [id],
                |row| row.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
            .unwrap_or(timestamp * 1000);
        let mut checks = json!({"source":source_label,"internal":internal,"activityTime":updated,"indexed":true});
        let mut durations = Vec::new();
        for part in parts
            .into_iter()
            .flatten()
            .filter(|path| extension(path, "jsonl"))
        {
            for row in json_rows(part)? {
                let payload = &row["payload"];
                if row["type"] == "event_msg" && payload["type"] == "task_complete" {
                    durations.push(payload["duration_ms"].as_u64());
                    if payload["last_agent_message"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty())
                    {
                        checks["hasCopyableAnswer"] = json!(true);
                    }
                }
            }
        }
        if !durations.is_empty() {
            checks["nativeTurnDurations"] = json!(durations);
        }
        Ok(checks)
    }
}

pub(super) fn capture_devin(
    appdata: &Path,
    root: &Path,
    expected: &mut Expectations,
) -> Outcome<()> {
    let path = appdata.join("Devin/cli/sessions.db");
    if !path.is_file() {
        return Ok(());
    }
    let input = open_readonly(&path)?;
    let snapshot = input.unchecked_transaction()?;
    let destination = root.join("devin/Devin/cli/sessions.db");
    fs::create_dir_all(destination.parent().unwrap())?;
    let output = Connection::open(destination)?;
    let pinned = env::var("ARCO_CORPUS_DEVIN_SESSION").ok();
    validate_pinned(&snapshot, pinned.as_deref())?;
    let mut query = snapshot.prepare(
        "SELECT id, last_activity_at FROM sessions WHERE hidden=0
         ORDER BY CASE WHEN id=?1 THEN 0 ELSE 1 END, last_activity_at DESC LIMIT ?2",
    )?;
    let mut rows = query.query(rusqlite::params![pinned, RECENT as i64])?;
    let mut count = 0;
    let mut used_receipt_case = false;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let time: i64 = row.get(1)?;
        let receipt_case =
            has_background_receipt(&snapshot, pinned.as_deref(), used_receipt_case, &id)?;
        used_receipt_case |= receipt_case;
        count += 1;
        copy_devin_session(&snapshot, &output, &id)?;
        add(
            expected,
            format!("devin:{id}"),
            if receipt_case {
                "Devin background exec and receipt".into()
            } else {
                format!("Devin native chain {count}")
            },
            json!({
                "indexed":true,"activityTime":time*1000
            }),
        );
    }
    Ok(())
}

fn copy_devin_session(snapshot: &Connection, output: &Connection, id: &str) -> Outcome<()> {
    for (table, select) in [
        (
            "sessions",
            "SELECT id,title,working_directory,created_at,last_activity_at,model,hidden,main_chain_id FROM sessions WHERE id=?1",
        ),
        (
            "message_nodes",
            "SELECT node_id,parent_node_id,session_id,created_at,chat_message FROM message_nodes WHERE session_id=?1",
        ),
        (
            "tool_call_state",
            "SELECT session_id,tool_call_id,tool_call_json,tool_call_update_json FROM tool_call_state WHERE session_id=?1",
        ),
    ] {
        copy_table(snapshot, output, table, select, &[id])?;
    }
    Ok(())
}

fn validate_pinned(snapshot: &Connection, pinned: Option<&str>) -> Outcome<()> {
    if let Some(id) = pinned {
        let found = snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND hidden=0)",
            [id],
            |row| row.get::<_, bool>(0),
        )?;
        if !found {
            return Err("Requested Devin session is missing from the visible inventory".into());
        }
    }
    Ok(())
}

fn has_background_receipt(
    snapshot: &Connection,
    pinned: Option<&str>,
    used_receipt_case: bool,
    id: &str,
) -> Outcome<bool> {
    Ok(match pinned {
        Some(pinned) => pinned == id,
        None if !used_receipt_case => snapshot.query_row(
            "SELECT EXISTS(SELECT 1 FROM message_nodes WHERE session_id=?1
                     AND chat_message LIKE '%Command running in background with ID:%')
                     AND EXISTS(SELECT 1 FROM message_nodes WHERE session_id=?1
                     AND chat_message LIKE '%\"get_output\"%')",
            [id],
            |row| row.get::<_, bool>(0),
        )?,
        None => false,
    })
}
