use std::{
    env,
    fs::{File, FileTimes},
    io::{BufRead, BufReader, Read, Write},
    time::SystemTime,
};

use arco_store_antigravity::sqlite::open_readonly;
use rusqlite::{
    Connection, params_from_iter,
    types::{ToSqlOutput, ValueRef},
};

use super::*;

const MAX_FILE: u64 = 20 * 1024 * 1024;
const MAX_ROWS: usize = 20_000;
const MAX_FILES_PER_SESSION: usize = 8;
const RECENT: usize = 4;

pub(super) fn run(repo: &Path) -> Outcome<()> {
    let scratch = repo.join(".orchestra");
    fs::create_dir_all(&scratch)?;
    if fs::canonicalize(&scratch)? != fs::canonicalize(repo)?.join(".orchestra") {
        return Err("Corpus directory redirects outside the repository".into());
    }
    let final_path = scratch.join("corpus");
    fs::create_dir_all(&final_path)?;
    if fs::canonicalize(&final_path)? != fs::canonicalize(&scratch)?.join("corpus") {
        return Err("Corpus directory redirects outside its expected location".into());
    }
    for name in [
        "expectations.json",
        "claude",
        "codex",
        "devin",
        "antigravity",
        "kiro",
        "acp",
    ] {
        if final_path.join(name).symlink_metadata().is_ok() {
            return Err("Move the existing corpus entries before recapture".into());
        }
    }
    let stage = tempfile::Builder::new()
        .prefix(".capture-")
        .tempdir_in(&final_path)?;
    let root = stage.path();
    let home = env::home_dir().ok_or("Home directory is unavailable")?;
    let arco = env::var_os("ARCO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".arco"));
    capture_transcripts(arco, home, root, final_path)
}

fn capture_transcripts(
    arco: PathBuf,
    home: PathBuf,
    root: &Path,
    final_path: PathBuf,
) -> Outcome<()> {
    let mut expected = Expectations::default();
    let origins = known_origins(&arco.join(crate::storage::INDEX_FILE))?;
    let claude_home = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    capture_claude(&claude_home.join("projects"), root, &origins, &mut expected)?;
    let codex_home = env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let delegation = if let Some(appdata) = env::var_os("APPDATA") {
        capture_devin(&PathBuf::from(appdata), root, &mut expected)?;
        read_devin_delegation(root, &expected)?
    } else {
        None
    };
    capture_codex(
        &codex_home,
        root,
        &origins,
        delegation.as_ref(),
        &mut expected,
    )?;
    capture_antigravity(&home, root, &mut expected)?;
    capture_kiro(&home, root, delegation.as_ref(), &mut expected)?;
    capture_wire(&arco.join("raw"), root, &mut expected)?;
    println!("| Source | Captured cases |");
    println!("| --- | ---: |");
    for agent in ["claude", "codex", "devin", "antigravity", "kiro", "acp"] {
        let count = expected
            .threads
            .keys()
            .filter(|id| id.split_once(':').is_some_and(|(key, _)| key == agent))
            .count();
        println!("| {agent} | {count} |");
    }
    if expected.threads.is_empty() {
        return Err("No native session samples found".into());
    }
    write_json(&root.join("expectations.json"), &expected)?;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_name() != "expectations.json" {
            fs::rename(entry.path(), final_path.join(entry.file_name()))?;
        }
    }
    fs::rename(
        root.join("expectations.json"),
        final_path.join("expectations.json"),
    )?;
    Ok(())
}

fn write_json(path: &Path, value: &impl Serialize) -> Outcome<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    let mut output = File::create(path)?;
    serde_json::to_writer_pretty(&mut output, value)?;
    writeln!(output)?;
    Ok(())
}

fn known_origins(path: &Path) -> Outcome<BTreeSet<String>> {
    if !path.is_file() {
        return Ok(BTreeSet::new());
    }
    let db = open_readonly(path)?;
    let mut statement = db.prepare("SELECT id FROM threads WHERE source='arco'")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn files(root: &Path, depth: usize) -> Vec<PathBuf> {
    if !root
        .symlink_metadata()
        .is_ok_and(|metadata| metadata.is_dir())
    {
        return Vec::new();
    }
    fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|entry| {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_file() => vec![path],
                Ok(kind) if kind.is_dir() && depth > 1 => files(&path, depth - 1),
                _ => Vec::new(),
            }
        })
        .collect()
}

fn order_recent(paths: &mut [PathBuf]) {
    paths.sort_by_cached_key(|path| {
        std::cmp::Reverse((
            path.metadata()
                .and_then(|metadata| metadata.modified())
                .ok(),
            path.clone(),
        ))
    });
}

fn extension(path: &Path, value: &str) -> bool {
    path.extension().is_some_and(|extension| extension == value)
}

fn bounded(path: &Path) -> bool {
    path.symlink_metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= MAX_FILE)
}

fn copy(source: &Path, destination: &Path) -> Outcome<()> {
    fs::create_dir_all(destination.parent().unwrap())?;
    let mut output = File::create(destination)?;
    let input = File::open(source)?;
    let metadata = input.metadata()?;
    let bytes = std::io::copy(
        &mut input.take(metadata.len().min(MAX_FILE + 1)),
        &mut output,
    )?;
    if bytes > MAX_FILE {
        return Err("Sample exceeded the per-file limit".into());
    }
    output.set_times(FileTimes::new().set_modified(metadata.modified()?))?;
    Ok(())
}

fn json_rows(path: &Path) -> Outcome<impl Iterator<Item = Value>> {
    Ok(BufReader::new(File::open(path)?.take(MAX_FILE))
        .split(b'\n')
        .map_while(std::result::Result::ok)
        .filter_map(|line| serde_json::from_slice(&line).ok()))
}

fn time(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        let time = humantime::parse_rfc3339(value.as_str()?).ok()?;
        i64::try_from(
            time.duration_since(SystemTime::UNIX_EPOCH)
                .ok()?
                .as_millis(),
        )
        .ok()
    })
}

fn fields(value: Value) -> BTreeMap<String, Value> {
    serde_json::from_value(value).unwrap()
}

fn add(expected: &mut Expectations, id: String, case: String, checks: Value) {
    expected.threads.insert(
        id,
        Expected {
            case,
            absent: false,
            checks: fields(checks),
        },
    );
}

struct Delegation {
    parent: String,
    launches: BTreeMap<String, Launch>,
}

struct Launch {
    call_id: String,
    seconds: i64,
    output: String,
    receipts: Vec<String>,
}

impl Delegation {
    fn without_printed_id(&self, child: &str, created: i64) -> Option<&Launch> {
        let mut matches = self.launches.values().filter(|launch| {
            (launch.seconds..=launch.seconds + 3).contains(&created)
                && !launch.output.contains(child)
                && launch
                    .receipts
                    .iter()
                    .all(|receipt| !receipt.contains(child))
        });
        let launch = matches.next()?;
        matches.next().is_none().then_some(launch)
    }

    fn with_receipt(&self, child: &str) -> Option<&Launch> {
        let marker = format!("session_id={child}");
        let mut matches = self.launches.values().filter(|launch| {
            launch
                .receipts
                .iter()
                .any(|text| text.lines().any(|line| line.trim() == marker))
        });
        let launch = matches.next()?;
        matches.next().is_none().then_some(launch)
    }
}

fn capture_wire(raw: &Path, root: &Path, expected: &mut Expectations) -> Outcome<()> {
    let mut paths = files(raw, 1);
    paths.retain(|path| extension(path, "jsonl") && bounded(path));
    order_recent(&mut paths);
    let mut rates = Vec::new();
    let mut replay = BTreeMap::new();
    let mut catalog = Vec::new();
    for path in paths.into_iter().take(64) {
        capture_frames(&path, &mut rates, &mut catalog, &mut replay, expected)?;
    }
    if !rates.is_empty() {
        let path = root.join("claude/rate_limits.jsonl");
        fs::create_dir_all(path.parent().unwrap())?;
        let mut file = File::create(path)?;
        for row in rates {
            serde_json::to_writer(&mut file, &row)?;
            writeln!(file)?;
        }
    }
    if !replay.is_empty() {
        write_json(
            &root.join("acp/replay.json"),
            &json!({"sessions":catalog,"updates":replay}),
        )?;
    }
    Ok(())
}

fn capture_frames(
    path: &Path,
    rates: &mut Vec<Value>,
    catalog: &mut Vec<Value>,
    replay: &mut BTreeMap<String, Vec<Value>>,
    expected: &mut Expectations,
) -> Outcome<()> {
    let mut load: Option<(Value, String, Value, Vec<Value>)> = None;
    for entry in json_rows(path)? {
        let Some(text) = entry["text"].as_str() else {
            continue;
        };
        let Ok(row) = serde_json::from_str::<Value>(text) else {
            continue;
        };
        let direction = entry["direction"].as_str();
        let params = &row["params"];
        match (direction, row["method"].as_str()) {
            (Some("sent"), Some("session/load")) => {
                if let Some(id) = params["sessionId"].as_str() {
                    load = Some((
                        row["id"].clone(),
                        id.to_owned(),
                        params["cwd"].clone(),
                        Vec::new(),
                    ));
                }
            }
            (Some("received"), Some("session/update")) => {
                if let Some((_, id, _, updates)) = &mut load
                    && params["sessionId"].as_str() == Some(id)
                    && updates.len() < MAX_ROWS
                {
                    updates.push(params.clone());
                }
            }
            (Some("received"), _) => {
                if row["type"] == "rate_limit_event" && rates.len() < 12 {
                    rates.push(row.clone());
                }
                if let Some((request, _, _, _)) = &load
                    && row["id"] == *request
                    && !request.is_null()
                {
                    let (_, id, cwd, updates) = load.take().unwrap();
                    if row.get("result").is_some() {
                        record_replay(id, cwd, updates, catalog, replay, expected);
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}
fn record_replay(
    id: String,
    cwd: Value,
    updates: Vec<Value>,
    catalog: &mut Vec<Value>,
    replay: &mut BTreeMap<String, Vec<Value>>,
    expected: &mut Expectations,
) {
    if !updates.is_empty() && updates.len() < MAX_ROWS && replay.len() < RECENT {
        catalog.push(json!({"sessionId":id,"cwd":cwd}));
        add(
            expected,
            format!("acp:{id}"),
            format!("Recorded ACP load {}", catalog.len()),
            json!({"indexed":true,"hasCopyableAnswer":true}),
        );
        replay.insert(id, updates);
    }
}

fn table_exists(db: &Connection, table: &str) -> rusqlite::Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        [table],
        |row| row.get(0),
    )
}

fn copy_table(
    input: &Connection,
    output: &Connection,
    table: &str,
    select: &str,
    params: &[&str],
) -> Outcome<()> {
    let mut query = input.prepare(select)?;
    let names: Vec<_> = query
        .column_names()
        .map(|name| format!("\"{}\"", name.replace('"', "\"\"")))
        .collect();
    let count = names.len();
    let transaction = output.unchecked_transaction()?;
    transaction.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS \"{table}\" ({})",
        names.join(",")
    ))?;
    let markers = vec!["?"; count].join(",");
    let mut insert = transaction.prepare(&format!("INSERT INTO \"{table}\" VALUES ({markers})"))?;
    let mut rows = query.query(params_from_iter(params))?;
    let mut size = 0;
    let mut row_count = 0;
    while let Some(row) = rows.next()? {
        let values = (0..count)
            .map(|index| row.get_ref(index))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        size += values
            .iter()
            .map(|value| match value {
                ValueRef::Text(value) | ValueRef::Blob(value) => value.len(),
                _ => 8,
            })
            .sum::<usize>();
        row_count += 1;
        if size > MAX_FILE as usize || row_count > MAX_ROWS {
            return Err(format!("Native table {table} sample exceeded the capture limit").into());
        }
        insert.execute(params_from_iter(
            values.into_iter().map(ToSqlOutput::Borrowed),
        ))?;
    }
    drop(insert);
    transaction.commit()?;
    Ok(())
}

#[path = "capture/providers.rs"]
mod providers;
use providers::*;
#[path = "capture/delegation.rs"]
mod delegation;
use delegation::*;
