use super::*;

pub(super) fn read_devin_delegation(
    root: &Path,
    expected: &Expectations,
) -> Outcome<Option<Delegation>> {
    let Some((parent, _)) = expected
        .threads
        .iter()
        .find(|(_, row)| row.case == "Devin background exec and receipt")
    else {
        return Ok(None);
    };
    let (_, id) = parent.split_once(':').unwrap();
    let db = open_readonly(&root.join("devin/Devin/cli/sessions.db"))?;
    let mut query = db.prepare(
        "WITH RECURSIVE chain(node_id, parent_node_id, created_at, chat_message) AS (
            SELECT node_id, parent_node_id, created_at, chat_message FROM message_nodes
            WHERE session_id=?1 AND node_id=(SELECT main_chain_id FROM sessions WHERE id=?1)
            UNION
            SELECT n.node_id,n.parent_node_id,n.created_at,n.chat_message FROM message_nodes n
              JOIN chain c ON n.node_id=c.parent_node_id WHERE n.session_id=?1
         ) SELECT created_at,chat_message FROM chain ORDER BY node_id",
    )?;
    let mut rows = query.query([id])?;
    let mut calls = BTreeMap::new();
    let mut launches: BTreeMap<String, Launch> = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let seconds: i64 = row.get(0)?;
        let raw: String = row.get(1)?;
        let Ok(message) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        for call in message["tool_calls"].as_array().into_iter().flatten() {
            if let Some(id) = call["id"].as_str() {
                calls.insert(id.to_owned(), (seconds, call.clone()));
            }
        }
        let Some((id, output)) = message["tool_call_id"]
            .as_str()
            .zip(message["content"].as_str())
        else {
            continue;
        };
        let Some((started, call)) = calls.get(id) else {
            continue;
        };
        track_launch(call, output, &mut launches, id, started);
    }
    Ok(Some(Delegation {
        parent: parent.clone(),
        launches,
    }))
}

fn track_launch(
    call: &Value,
    output: &str,
    launches: &mut BTreeMap<String, Launch>,
    id: &str,
    started: &i64,
) {
    let args = &call["arguments"];
    match call["name"].as_str() {
        Some("exec")
            if args["command"]
                .as_str()
                .is_some_and(|command| command.to_ascii_lowercase().contains("peer-run")) =>
        {
            if let Some(handle) = output
                .trim()
                .strip_prefix("Command running in background with ID: ")
            {
                launches.insert(
                    handle.to_owned(),
                    Launch {
                        call_id: id.to_owned(),
                        seconds: *started,
                        output: output.into(),
                        receipts: Vec::new(),
                    },
                );
            }
        }
        Some("get_output") => {
            if let Some(launch) = args["shell_id"]
                .as_str()
                .and_then(|handle| launches.get_mut(handle))
            {
                launch.receipts.push(output.into());
            }
        }
        _ => {}
    }
}

pub(super) fn expect_parent(
    checks: &mut Value,
    delegation: &Delegation,
    launch: &Launch,
    confidence: &str,
) {
    checks["parent"] = json!(delegation.parent);
    checks["parentConfidence"] = json!(confidence);
    checks["parentToolCallId"] = json!(launch.call_id);
    checks["parentToolListsChild"] = json!(true);
    checks["defaultRoot"] = json!(false);
}

pub(super) fn capture_antigravity(
    home: &Path,
    root: &Path,
    expected: &mut Expectations,
) -> Outcome<()> {
    for (folder, label) in [("antigravity", "desktop"), ("antigravity-cli", "CLI store")] {
        let source = home.join(".gemini").join(folder);
        let destination = root.join("antigravity/.gemini").join(folder);
        let mut paths = files(&source.join("conversations"), 1);
        paths.retain(|path| extension(path, "db") && bounded(path));
        order_recent(&mut paths);
        let summaries = source.join("conversation_summaries.db");
        let summaries = if summaries.is_file() {
            fs::create_dir_all(destination.join("conversations"))?;
            Some((
                open_readonly(&summaries)?,
                Connection::open(destination.join("conversation_summaries.db"))?,
            ))
        } else {
            None
        };
        let mut count = 0;
        for path in paths.into_iter().take(32) {
            let Some(id) = path.file_stem().and_then(|id| id.to_str()) else {
                continue;
            };
            let input = open_readonly(&path)?;
            if !input.query_row("SELECT EXISTS(SELECT 1 FROM steps)", [], |row| {
                row.get::<_, bool>(0)
            })? {
                continue;
            }
            count += 1;
            copy_steps(&input, &destination, &path, id, summaries.as_ref())?;
            add(
                expected,
                format!("antigravity:{id}"),
                format!("Antigravity {label} steps {count}"),
                json!({"indexed":true}),
            );
            if count == 2 {
                break;
            }
        }
    }
    Ok(())
}

fn copy_steps(
    input: &Connection,
    destination: &Path,
    path: &Path,
    id: &str,
    summaries: Option<&(Connection, Connection)>,
) -> Outcome<()> {
    let output_path = destination
        .join("conversations")
        .join(path.file_name().unwrap());
    fs::create_dir_all(output_path.parent().unwrap())?;
    let output = Connection::open(&output_path)?;
    copy_table(
        input,
        &output,
        "steps",
        "SELECT idx,step_type,status,step_payload,error_details FROM steps",
        &[],
    )?;
    if table_exists(input, "trajectory_metadata_blob")? {
        copy_table(
            input,
            &output,
            "trajectory_metadata_blob",
            "SELECT id,data FROM trajectory_metadata_blob WHERE id='main'",
            &[],
        )?;
    }
    if let Some((input, output)) = summaries {
        for (table, select) in [
            (
                "conversation_summaries",
                "SELECT conversation_id,title,preview,last_modified_time,workspace_uris,source,app_data_dir,parent_conversation_id,raw_summary FROM conversation_summaries WHERE conversation_id=?1",
            ),
            (
                "conversation_parents",
                "SELECT conversation_id,parent_id FROM conversation_parents WHERE conversation_id=?1",
            ),
        ] {
            if table_exists(input, table)? {
                copy_table(input, output, table, select, &[id])?;
            }
        }
    }
    drop(output);
    File::options()
        .write(true)
        .open(&output_path)?
        .set_times(FileTimes::new().set_modified(path.metadata()?.modified()?))?;
    Ok(())
}

pub(super) fn capture_kiro(
    home: &Path,
    root: &Path,
    delegation: Option<&Delegation>,
    expected: &mut Expectations,
) -> Outcome<()> {
    let source = home.join(".kiro/sessions");
    let destination = root.join("kiro/.kiro/sessions");
    let mut paths = files(&source, 3);
    paths.retain(|path| {
        path.file_name().is_some_and(|name| name == "session.json") && bounded(path)
    });
    order_recent(&mut paths);
    let mut list = Vec::new();
    for path in paths.into_iter().take(24) {
        let value: Value = serde_json::from_reader(File::open(&path)?.take(MAX_FILE))?;
        let Some(id) = value["id"].as_str() else {
            continue;
        };
        let messages = path.with_file_name("messages.jsonl");
        if !bounded(&messages) {
            continue;
        }
        for file in [&path, &messages] {
            copy(file, &destination.join(file.strip_prefix(&source)?))?;
        }
        let cwd = value["workspacePaths"]
            .get(0)
            .or_else(|| value["rootPaths"].get(0));
        list.push(json!({
            "sessionId":id,"cwd":cwd,"title":value["title"],"updatedAt":value["lastModifiedAt"],
        }));
        let mut checks = json!({
            "createdAt": time(&value["createdAt"]),
            "activityTime": time(&value["lastModifiedAt"]).unwrap_or_default(),
            "internal": value["_meta"]["kiro"]["nonInteractive"] == true,
        });
        let launch = delegation.and_then(|delegation| delegation.with_receipt(id));
        let label = if let (Some(delegation), Some(launch)) = (delegation, launch) {
            expect_parent(&mut checks, delegation, launch, "exact");
            "wrapper receipt"
        } else {
            "native session"
        };
        add(
            expected,
            format!("kiro:{id}"),
            format!("Kiro {label} {}", list.len()),
            checks,
        );
    }
    write_json(&root.join("kiro/replay.json"), &json!({"sessions":list}))?;
    Ok(())
}
