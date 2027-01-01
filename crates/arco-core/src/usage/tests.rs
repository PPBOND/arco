use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    time::{Duration, UNIX_EPOCH},
};

use arco_agent_api::{
    Agent, AgentOptions, EventSink, Session, SessionPage, SignIn, StartRequest, Transcript,
    async_trait,
};
use arco_proto::{
    AgentInfo,
    rpc::{UsageRow, UsageSummaryParams, UsageTokens},
};
use serde_json::{Value, json};

use super::{records::records, *};
use crate::{home::Home, registry::Registry};

const DAY: i64 = 86_400_000;
/// 2026-12-22 00:00 UTC.
const MONDAY: i64 = 1_797_897_600_000;

/// Counts what changed in an agent's folder and says what the store holds then.
struct Counter {
    agent: &'static str,
    root: tempfile::TempDir,
    store: Store,
}

impl Counter {
    fn new(agent: &'static str) -> Self {
        Self {
            agent,
            root: tempfile::tempdir().unwrap(),
            store: Store::temporary(),
        }
    }

    fn write(&self, name: &str, rows: &[Value]) {
        write(&self.root.path().join(name), rows);
    }

    /// Reads the changed files. Returns how many there were.
    fn read(&mut self) -> usize {
        let known = self.store.stamps(self.agent).unwrap();
        let mut changed = records(self.agent, &[self.root.path().into()]).unwrap();
        changed.retain(|record| known.get(&record.name) != Some(&record.stamp));
        for record in &changed {
            let position = self.store.position(record).unwrap();
            let reading = records::read(record, position).unwrap();
            self.store.save(record, &reading).unwrap();
        }
        changed.len()
    }

    fn rows(&self, bounds: &[i64], detail: bool) -> Vec<UsageRow> {
        let params = UsageSummaryParams {
            bounds: bounds.to_vec(),
            detail: Some(detail),
        };
        self.store.rows(&params, &[self.agent.into()]).unwrap()
    }

    /// Turns, requests, input, cached input, output and reasoning of both days.
    fn total(&self) -> [u64; 6] {
        let rows = self.rows(&[MONDAY, MONDAY + 2 * DAY], false);
        rows.first().map_or([0; 6], |row| numbers(&row.tokens))
    }
}

fn numbers(used: &UsageTokens) -> [u64; 6] {
    [
        used.turns,
        used.requests,
        used.input,
        used.cached_input,
        used.output,
        used.reasoning,
    ]
}

fn write(path: &Path, rows: &[Value]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn at(minutes: i64) -> String {
    time(MONDAY + minutes * 60_000)
}

fn time(ms: i64) -> String {
    humantime::format_rfc3339_millis(UNIX_EPOCH + Duration::from_millis(ms as u64)).to_string()
}
mod codex {
    use super::*;

    const FILE: &str = "sessions/2026/12/22/rollout-2026-12-22T08-00-00-01a29da7-9892-735b-a0c4-8040393e796f.jsonl";

    fn meta(extra: Value) -> Value {
        let mut payload = json!({"id": "one", "cwd": "/work/arco"});
        for (key, value) in extra.as_object().unwrap() {
            payload[key] = value.clone();
        }
        json!({"timestamp": at(0), "ordinal": 0, "type": "session_meta", "payload": payload})
    }

    fn turn(minutes: i64, id: &str, model: &str) -> Value {
        json!({"timestamp": at(minutes), "ordinal": 9, "type": "turn_context",
            "payload": {"turn_id": id, "model": model, "cwd": "/work/arco"}})
    }

    fn count(minutes: i64, total: u64, last: u64) -> Value {
        json!({"timestamp": at(minutes), "ordinal": 9, "type": "event_msg", "payload": {"type": "token_count",
            "info": {
                "total_token_usage": {"total_tokens": total},
                "last_token_usage": {"input_tokens": last - 10, "cached_input_tokens": last / 2,
                    "output_tokens": 10, "reasoning_output_tokens": 4, "total_tokens": last},
            },
            "rate_limits": {"primary": {"used_percent": 3.0}}}})
    }

    #[test]
    fn a_growing_rollout_is_read_on_and_a_repeated_count_adds_nothing() {
        let mut counter = Counter::new("codex");
        counter.write(
            FILE,
            &[
                meta(json!({})),
                turn(1, "a", "gpt-6.3-astra"),
                count(2, 100, 100),
                // Only the limits changed.
                count(3, 100, 100),
                count(4, 300, 200),
            ],
        );
        assert_eq!(counter.read(), 1);
        assert_eq!(counter.total(), [1, 2, 280, 150, 20, 8]);
        let priced = counter.rows(&[MONDAY, MONDAY + DAY], true)[0]
            .estimate
            .unwrap();
        assert_eq!((priced.tokens, priced.usd_nanos), (300, 1_900_000));
        assert_eq!(counter.read(), 0);

        counter.write(FILE, &[turn(20, "b", "gpt-6.3-astra"), count(21, 400, 100)]);
        // A line that Codex is still writing waits for its end.
        let path = counter.root.path().join(FILE);
        let half = count(22, 500, 100).to_string();
        let (start, end) = half.split_at(40);
        write!(
            fs::OpenOptions::new().append(true).open(&path).unwrap(),
            "{start}"
        )
        .unwrap();
        assert_eq!(counter.read(), 1);
        assert_eq!(counter.total(), [2, 3, 370, 200, 30, 12]);
        writeln!(
            fs::OpenOptions::new().append(true).open(&path).unwrap(),
            "{end}"
        )
        .unwrap();
        assert_eq!(counter.read(), 1);
        assert_eq!(counter.total(), [2, 4, 460, 250, 40, 16]);
    }

    #[test]
    fn a_rollout_written_anew_replaces_its_counts() {
        let mut counter = Counter::new("codex");
        counter.write(
            FILE,
            &[meta(json!({})), turn(1, "a", "m"), count(2, 100, 100)],
        );
        counter.read();
        fs::remove_file(counter.root.path().join(FILE)).unwrap();
        counter.write(
            FILE,
            &[
                meta(json!({"cwd": "/work/other"})),
                turn(1, "a", "m"),
                count(2, 50, 50),
                count(5, 120, 70),
            ],
        );
        counter.read();
        assert_eq!(counter.total(), [1, 2, 100, 60, 20, 8]);
        let rows = counter.rows(&[MONDAY, MONDAY + DAY], true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model.as_deref(), Some("m"));
        assert!(rows[0].cwd.as_ref().unwrap().ends_with("other"));
    }

    #[test]
    fn the_history_a_child_starts_with_is_not_its_own() {
        let mut counter = Counter::new("codex");
        let mut copied = [turn(0, "old", "m"), count(0, 900, 900)];
        copied[0]["ordinal"] = json!(2);
        copied[1]["ordinal"] = json!(3);
        let [first, second] = copied;
        let mut parent = meta(json!({"cwd": "/work/parent"}));
        parent["ordinal"] = json!(1);
        counter.write(
            FILE,
            &[
                meta(json!({"forked_from_id": "two", "subagent_history_start_ordinal": 9})),
                parent,
                first,
                second,
                turn(1, "new", "m"),
                count(2, 60, 60),
            ],
        );
        counter.read();
        assert_eq!(counter.total(), [1, 1, 50, 30, 10, 4]);
        let rows = counter.rows(&[MONDAY, MONDAY + DAY], true);
        assert!(rows[0].cwd.as_ref().unwrap().ends_with("arco"));
    }

    #[test]
    fn the_history_that_an_older_codex_copied_into_a_fork_is_not_its_own() {
        let mut counter = Counter::new("codex");
        let later = |mut row: Value, ms: i64| {
            row["timestamp"] = json!(time(MONDAY + ms));
            row.as_object_mut().unwrap().remove("ordinal");
            row
        };
        counter.write(
            FILE,
            &[
                later(meta(json!({"forked_from_id": "two"})), 0),
                later(turn(0, "old", "m"), 2),
                later(count(0, 900, 900), 400),
                later(turn(0, "older", "m"), 900),
                later(count(0, 1900, 1000), 1350),
                // From here on it is the fork's own.
                later(turn(0, "new", "m"), 5000),
                later(count(0, 1960, 60), 8000),
                later(count(0, 2060, 100), 8200),
            ],
        );
        counter.read();
        assert_eq!(counter.total(), [1, 2, 140, 80, 20, 8]);
    }

    #[test]
    fn the_first_home_owns_each_rollout_once() {
        let root = tempfile::tempdir().unwrap();
        let homes = [root.path().join("z-primary"), root.path().join("a-other")];
        let primary = homes[0].join(FILE);
        write(&primary, &[count(1, 100, 100)]);
        write(&homes[1].join(FILE), &[count(1, 200, 200)]);
        // Separate the copies in path order so an adjacent-path check would miss one.
        let other = homes[1].join(FILE.replace("01a29da7", "01a29da8"));
        write(&other, &[count(2, 50, 50)]);

        let found = records("codex", &homes).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().any(|record| record.path == primary));
        assert!(found.iter().any(|record| record.path == other));
    }

    #[cfg(feature = "codex")]
    #[test]
    fn a_rollout_that_codex_compressed_or_archived_counts_once() {
        let mut counter = Counter::new("codex");
        let rows = [meta(json!({})), turn(1, "a", "m"), count(2, 100, 100)];
        counter.write(FILE, &rows);
        counter.read();
        let before = counter.total();
        let plain = counter.root.path().join(FILE);
        let packed = zstd::encode_all(fs::File::open(&plain).unwrap(), 3).unwrap();
        fs::write(plain.with_extension("jsonl.zst"), &packed).unwrap();
        // Both are there for a moment.
        assert_eq!(counter.read(), 0);
        fs::remove_file(&plain).unwrap();
        assert_eq!(counter.read(), 1);
        assert_eq!(counter.total(), before);

        let archive = counter.root.path().join("archived_sessions");
        fs::create_dir_all(&archive).unwrap();
        fs::rename(
            plain.with_extension("jsonl.zst"),
            archive.join(plain.with_extension("jsonl.zst").file_name().unwrap()),
        )
        .unwrap();
        counter.read();
        assert_eq!(counter.total(), before);
    }

    #[test]
    fn the_caller_says_where_its_days_start() {
        let mut counter = Counter::new("codex");
        counter.write(
            FILE,
            &[
                meta(json!({})),
                turn(1, "a", "small"),
                count(2, 100, 100),
                turn(23 * 60, "b", "large"),
                count(23 * 60 + 1, 300, 200),
                count(25 * 60, 700, 400),
            ],
        );
        counter.read();
        let periods = |bounds: &[i64]| -> Vec<(u32, u64)> {
            let rows = counter.rows(bounds, false);
            rows.iter()
                .map(|row| (row.period, row.tokens.requests))
                .collect()
        };
        assert_eq!(
            periods(&[MONDAY, MONDAY + DAY, MONDAY + 2 * DAY]),
            [(0, 2), (1, 1)]
        );
        // Eight hours ahead the second request already belongs to Tuesday.
        let ahead = MONDAY - 8 * 3_600_000;
        assert_eq!(
            periods(&[ahead, ahead + DAY, ahead + 2 * DAY]),
            [(0, 1), (1, 2)]
        );
        assert_eq!(periods(&[MONDAY + 2 * DAY, MONDAY + 3 * DAY]), []);
        let models: Vec<_> = counter
            .rows(&[MONDAY, MONDAY + 2 * DAY], true)
            .into_iter()
            .map(|row| (row.model.unwrap(), row.tokens.turns, row.tokens.requests))
            .collect();
        assert_eq!(models, [("large".into(), 1, 2), ("small".into(), 1, 1)]);
    }
}

#[test]
fn a_claude_message_counts_once_however_many_rows_and_files_have_it() {
    let mut counter = Counter::new("claude");
    let user = |id: &str, content: Value| json!({"type": "user", "uuid": id, "cwd": "/work/arco", "timestamp": at(1), "message": {"role": "user", "content": content}});
    let answer = |id: &str, output: u64| {
        json!({"type": "assistant", "uuid": format!("{id}-{output}"), "cwd": "/work/arco", "timestamp": at(2),
            "message": {"id": id, "role": "assistant", "model": "claude-opus-5-5", "content": [],
                "usage": {"input_tokens": 1, "cache_creation_input_tokens": 9, "cache_read_input_tokens": 90, "output_tokens": output}}})
    };
    let rows = [
        user("u1", json!("Fix it")),
        answer("msg_1", 5),
        answer("msg_1", 30),
        user("u2", json!([{"type": "tool_result", "content": "ok"}])),
        answer("msg_2", 7),
    ];
    counter.write(
        "-work-arco/0b1c6a52-0000-4000-8000-000000000001.jsonl",
        &rows,
    );
    counter.read();
    assert_eq!(counter.total(), [1, 2, 200, 180, 37, 0]);

    // A resumed session starts with a copy of the other one.
    counter.write(
        "-work-arco/0b1c6a52-0000-4000-8000-000000000002.jsonl",
        &rows,
    );
    counter.write(
        "-work-arco/0b1c6a52-0000-4000-8000-000000000002.jsonl",
        &[user("u3", json!("Go on")), answer("msg_3", 11)],
    );
    // A child of the session has a file of its own.
    counter.write(
        "-work-arco/0b1c6a52-0000-4000-8000-000000000002/subagents/agent-a.jsonl",
        &[answer("msg_4", 2)],
    );
    counter.read();
    assert_eq!(counter.total(), [2, 4, 400, 360, 50, 0]);
}

#[test]
fn a_pi_fork_adds_only_what_is_new_in_it() {
    let mut counter = Counter::new("pi");
    let header =
        |id: &str| json!({"type": "session", "id": id, "cwd": "/work/arco", "timestamp": at(0)});
    let user = |id: &str| json!({"type": "message", "id": id, "timestamp": at(1), "message": {"role": "user", "content": "Go"}});
    let answer = |id: &str, minutes: i64| {
        json!({"type": "message", "id": id, "timestamp": at(minutes), "message": {"role": "assistant", "provider": "magpie",
            "model": "claude/claude-opus-5-6", "content": [],
            "usage": {"input": 1, "output": 5, "cacheRead": 100, "cacheWrite": 9, "totalTokens": 115, "reasoning": 2}}})
    };
    let rows = [user("a1"), answer("a2", 2)];
    counter.write("--work--/2026-12-22T00-00-00_one.jsonl", &[header("one")]);
    counter.write("--work--/2026-12-22T00-00-00_one.jsonl", &rows);
    counter.write("--work--/2026-12-22T01-00-00_two.jsonl", &[header("two")]);
    counter.write("--work--/2026-12-22T01-00-00_two.jsonl", &rows);
    // The short id was drawn again, at another time.
    counter.write("--work--/2026-12-22T01-00-00_two.jsonl", &[answer("a2", 9)]);
    counter.read();
    assert_eq!(counter.total(), [1, 2, 220, 200, 10, 4]);
}

/// An agent that is only there for its records.
struct Idle;

#[async_trait]
impl Agent for Idle {
    fn id(&self) -> &str {
        "claude"
    }
    async fn info(&self) -> AgentInfo {
        crate::registry::disabled_info("claude")
    }
    async fn authenticate(&self, _: &str) -> Result<SignIn> {
        unreachable!()
    }
    async fn options(
        &self,
        _: Option<&Path>,
        _: &BTreeMap<String, String>,
    ) -> Result<AgentOptions> {
        unreachable!()
    }
    async fn list(&self, _: Option<String>) -> Result<SessionPage> {
        unreachable!()
    }
    async fn read(&self, _: &str, _: Option<&Path>) -> Result<Transcript> {
        unreachable!()
    }
    async fn start(&self, _: StartRequest, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn attach(&self, _: &str, _: Option<&Path>, _: EventSink) -> Result<Arc<dyn Session>> {
        unreachable!()
    }
    async fn shutdown(&self) {}
}

#[tokio::test]
async fn a_summary_reads_the_records_on_request() {
    let root = tempfile::tempdir().unwrap();
    let store = root.path().join("projects");
    let row = |id: &str| {
        json!({"type": "assistant", "cwd": "/work/arco", "timestamp": at(2), "message": {"id": id, "role": "assistant",
            "model": "claude-opus-5-5", "usage": {"input_tokens": 3, "output_tokens": 4}}})
    };
    let file = store.join("-work/0b1c6a52-0000-4000-8000-000000000001.jsonl");
    write(&file, &[row("msg_1")]);
    let home = Home::open(root.path().join(".arco"), root.path().into()).unwrap();
    let registry = Registry::new([Arc::new(Idle) as Arc<dyn Agent>])
        .unwrap()
        .watch_history("claude", vec![store]);
    let core = Core::new(home, registry);
    // On a slow disk the first answers come before the read is done, and say so.
    let ask = async |bounds: Vec<i64>| {
        loop {
            let params = UsageSummaryParams {
                bounds: bounds.clone(),
                detail: None,
            };
            let summary = core.usage_summary(params).await?;
            if summary.reading.is_none() {
                return Result::Ok(summary);
            }
        }
    };
    let summary = ask(vec![MONDAY, MONDAY + DAY]).await.unwrap();
    assert_eq!(summary.agents, ["claude"]);
    assert_eq!(numbers(&summary.rows[0].tokens), [0, 1, 3, 0, 4, 0]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let data = fs::metadata(root.path().join(".arco/usage-v1.db")).unwrap();
        assert_eq!(data.permissions().mode() & 0o777, 0o600);
    }

    // What the agent writes next is there once the last look is old enough.
    write(&file, &[row("msg_2")]);
    let again = ask(vec![MONDAY, MONDAY + DAY]).await.unwrap();
    assert_eq!(again.rows, summary.rows);
    *core.usage.looked.lock().unwrap() = None;
    let later = ask(vec![MONDAY, MONDAY + DAY]).await.unwrap();
    assert_eq!(numbers(&later.rows[0].tokens), [0, 2, 6, 0, 8, 0]);

    for bounds in [vec![], vec![MONDAY], vec![MONDAY, MONDAY], vec![2, 1]] {
        assert!(ask(bounds).await.is_err());
    }
    assert!(ask((0..402).collect()).await.is_err());
}

/// Counts the real records of this machine: `ARCO_USAGE_LIVE=<folder of an agent> cargo test ...
/// -- --ignored live`. It only reads them.
#[test]
#[ignore = "reads the session files of this machine"]
fn live() {
    let Some(folder) = std::env::var_os("ARCO_USAGE_LIVE") else {
        return;
    };
    let agent = std::env::var("ARCO_USAGE_AGENT").unwrap_or_else(|_| "codex".into());
    let root = tempfile::tempdir().unwrap();
    let mut store = Store::open(root.path()).unwrap();
    let started = Instant::now();
    let found = records(&agent, &[folder.into()]).unwrap();
    println!("{} files listed in {:.2?}", found.len(), started.elapsed());
    let started = Instant::now();
    let mut slowest = Duration::ZERO;
    for record in &found {
        let one = Instant::now();
        let reading = records::read(record, None).unwrap();
        store.save(record, &reading).unwrap();
        slowest = slowest.max(one.elapsed());
    }
    println!("read in {:.2?}, slowest {slowest:.2?}", started.elapsed());
    let started = Instant::now();
    let now = crate::now();
    let start = now - now % DAY - 365 * DAY;
    let bounds: Vec<i64> = (0..=366).map(|day| start + day * DAY).collect();
    let ask = |detail: bool| {
        store
            .rows(
                &UsageSummaryParams {
                    bounds: bounds.clone(),
                    detail: Some(detail),
                },
                std::slice::from_ref(&agent),
            )
            .unwrap()
    };
    let rows = ask(false);
    println!("{} rows of a year in {:.2?}", rows.len(), started.elapsed());
    for row in rows.iter().rev().take(8) {
        println!("day -{}: {:?}", 365 - row.period, row.tokens);
    }
    println!(
        "{} rows with detail, {} bytes",
        ask(true).len(),
        serde_json::to_vec(&ask(true)).unwrap().len()
    );
}
