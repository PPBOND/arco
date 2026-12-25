//! A Pi session that grows is indexed from its new records. Every test here has a second core that
//! reads the whole file each time, and compares all that the two indexes hold.
use super::*;
use serde_json::Value;
use std::io::Write;

struct Pair {
    file: std::path::PathBuf,
    /// The first one always reads whole files.
    cores: [Arc<Core>; 2],
    agent: Arc<dyn Agent>,
    newest: Option<String>,
    records: usize,
    _root: tempfile::TempDir,
}

impl Pair {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("sessions");
        fs::create_dir(&folder).unwrap();
        Self::over(root, folder.join("time_x.jsonl"))
    }

    fn over(root: tempfile::TempDir, file: std::path::PathBuf) -> Self {
        let folder = file.parent().unwrap().to_path_buf();
        let agent: Arc<dyn Agent> = Arc::new(arco_agent_pi::PiAgent::new(
            arco_agent_api::process::SpawnSpec::new("no-such-pi"),
            folder.clone(),
        ));
        let cores = ["whole", "grown"].map(|name| {
            let registry = Registry::new([agent.clone()])
                .unwrap()
                .watch_history("pi", vec![folder.clone()]);
            let home = Home::open(root.path().join(name), root.path().into()).unwrap();
            Core::new(home, registry)
        });
        cores[0]
            .native_reads
            .pi
            .disable
            .store(true, Ordering::Relaxed);
        Self {
            file,
            cores,
            agent,
            newest: None,
            records: 0,
            _root: root,
        }
    }

    /// Sessions of another agent that the commands of this one can have started.
    fn children(&self) {
        for n in 0..24 {
            let mut record = blank(&format!("batch-{n}"));
            record.source = if n % 3 == 0 {
                ThreadSource::Unknown
            } else {
                ThreadSource::Exec
            };
            record.cwd = Some("C:/work".into());
            record.created_at = Some(AT + n * 60_000 + 500);
            let child = crate::service::summary("codex", record);
            for core in &self.cores {
                core.store
                    .mark(&child, None, "precise", &child.title)
                    .unwrap();
            }
        }
    }

    fn begin(&mut self, pad: usize) {
        let row = json!({"version":3,"id":"x","cwd":"C:/work","timestamp":iso(0)});
        let row = format!("{{\"type\":\"session\",{}}}\n", fields(&row));
        fs::write(&self.file, row).unwrap();
        (self.newest, self.records) = (None, 0);
        let message =
            json!({"role":"user","content":"findneedle","timestamp":AT,"padding":"x".repeat(pad)});
        self.add("message", json!({"message":message}));
    }

    fn write(&self, text: &str) {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.file)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    fn add(&mut self, kind: &str, rest: Value) {
        let parent = self.newest.clone();
        self.under(parent, kind, rest);
    }

    fn under(&mut self, parent: Option<String>, kind: &str, rest: Value) {
        self.records += 1;
        let id = format!("r{}", self.records);
        let ids = json!({"id":id,"parentId":parent,"timestamp":iso(self.records)});
        // Pi writes the role of a message first, and the ids of a shown note behind its text.
        let mut rest = rest;
        let rest = match rest.get_mut("message").and_then(Value::as_object_mut) {
            Some(message) => {
                let role = message.remove("role").unwrap();
                format!(
                    "\"message\":{{\"role\":{role},{}}}",
                    fields(&rest["message"])
                )
            }
            None => fields(&rest),
        };
        let ids = fields(&ids);
        let text = if kind == "custom_message" {
            format!("{{\"type\":\"{kind}\",{rest},{ids}}}\n")
        } else {
            format!("{{\"type\":\"{kind}\",{ids},{rest}}}\n")
        };
        self.write(&text);
        self.newest = Some(id);
    }

    fn time(&self) -> i64 {
        AT + self.records as i64 * 1000
    }

    fn said(&mut self, text: &str) {
        let message = json!({"role":"user","content":text,"timestamp":self.time()});
        self.add("message", json!({"message":message}));
    }

    fn reply(&mut self, content: Value, stop: &str) {
        let message = json!({"role":"assistant","content":content,"model":format!("m-{stop}"),
            "stopReason":stop,"timestamp":self.time(),"usage":{"input":17,"output":3,"totalTokens":20},
            "errorMessage":(stop == "error").then_some("529 overloaded")});
        self.add("message", json!({"message":message}));
    }

    fn result(&mut self, call: &str, content: Value, failed: bool) {
        let message = json!({"role":"toolResult","toolCallId":call,"isError":failed,
            "content":content,"timestamp":self.time()});
        self.add("message", json!({"message":message}));
    }

    fn command(&mut self, id: &str, command: &str) {
        self.reply(
            json!([tool(id, "bash", json!({"command":command}))]),
            "toolUse",
        );
    }

    async fn scan(&self, core: &Arc<Core>) -> Synced {
        core.scan(
            &core.registry(),
            &self.agent,
            false,
            true,
            &PastReads::default(),
        )
        .await
        .unwrap()
    }

    async fn drain(&self, core: &Arc<Core>, synced: &mut Synced) -> Result<()> {
        core.drain(&core.registry(), &self.agent, synced, None)
            .await?;
        assert_eq!(synced.failed, 0);
        Ok(())
    }

    /// Indexes with both cores and gives how long each took.
    async fn index(&self, step: usize) -> [Duration; 2] {
        let mut times = [Duration::ZERO; 2];
        for at in [step % 2, 1 - step % 2] {
            let start = std::time::Instant::now();
            let mut synced = self.scan(&self.cores[at]).await;
            self.drain(&self.cores[at], &mut synced).await.unwrap();
            times[at] = start.elapsed();
        }
        self.compare(&format!("step {step}"));
        times
    }

    fn compare(&self, when: &str) {
        let rows = [0, 1].map(|at| self.cores[at].store.pi_rows());
        for (table, (whole, grown)) in rows[0].iter().zip(&rows[1]).enumerate() {
            assert_eq!(whole.len(), grown.len(), "{when}, table {table}");
            for (whole, grown) in whole.iter().zip(grown) {
                assert!(whole == grown, "{when}, table {table}");
            }
        }
        let [whole, grown] = [0, 1].map(|at| {
            let query = serde_json::from_value(json!({"query":"findneedle"})).unwrap();
            json!(self.cores[at].search(query).unwrap().hits)
        });
        assert_eq!(whole, grown, "{when}");
    }

    /// How often the second core got by with the new records.
    fn grown(&self) -> usize {
        self.cores[1]
            .native_reads
            .pi
            .appended
            .load(Ordering::Relaxed)
    }
}

const AT: i64 = 1_766_500_000_000;

fn iso(second: usize) -> String {
    // 1766500000 is 2025-12-23T14:26:40Z.
    let at = 14 * 3600 + 26 * 60 + 40 + second;
    let (hours, seconds) = (at / 3600, at % 3600);
    format!(
        "2025-12-23T{hours:02}:{:02}:{:02}.000Z",
        seconds / 60,
        seconds % 60
    )
}

/// An object without its braces.
fn fields(row: &Value) -> String {
    let row = row.to_string();
    row[1..row.len() - 1].to_owned()
}

fn text(text: &str) -> Value {
    json!({"type":"text","text":text})
}

fn tool(id: &str, name: &str, arguments: Value) -> Value {
    json!({"type":"toolCall","id":id,"name":name,"arguments":arguments})
}

fn blank(id: &str) -> arco_agent_api::SessionRecord {
    arco_agent_api::SessionRecord {
        native_id: id.into(),
        title: id.into(),
        preview: Some("findneedle".into()),
        cwd: None,
        created_at: None,
        updated_at: AT,
        source: ThreadSource::Exec,
        origin: None,
        model: None,
        resumable: true,
        parent_native_id: None,
        internal: false,
    }
}

struct Random(u32);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 16) as usize % limit
    }
}

/// One thing that Pi can write next. `open` holds the calls without a result.
fn go_on(pair: &mut Pair, random: &mut Random, open: &mut Vec<String>, ended: &mut bool) {
    let n = pair.records;
    match random.below(15) {
        0..=5 if !open.is_empty() => {
            let id = open.remove(random.below(open.len()));
            let failed = random.below(5) == 0;
            let child = random.below(24);
            let content = match random.below(6) {
                0 => json!([text(&format!("session id: batch-{child}"))]),
                1 => json!([text(&format!("{{\"threadId\":\"codex:batch-{child}\"}}"))]),
                2 => json!([{"type":"image","mimeType":"image/png","data":"A".repeat(400_000)}]),
                3 => json!([text(&"output ".repeat(random.below(9000)))]),
                _ => json!([text("done")]),
            };
            pair.result(&id, content, failed);
        }
        0..=6 => {
            let mut content = vec![text(&format!("findneedle {n}"))];
            for part in 0..random.below(4) {
                let id = format!("call-{n}-{part}");
                let (name, input) = match random.below(6) {
                    0 => ("bash", json!({"command":"codex exec \"findneedle\""})),
                    1 => ("bash", json!({"command":"python worker.py --all"})),
                    2 => ("bash", json!({"command":"cargo test"})),
                    3 => ("agent", json!({"prompt":"findneedle"})),
                    4 => ("read", json!({"path":"a.png"})),
                    _ => ("mcp__server__tool", json!({"query":"x"})),
                };
                content.push(tool(&id, name, input));
                open.push(id);
            }
            let stop = ["toolUse", "toolUse", "toolUse", "stop", "aborted", "error"];
            let stop = stop[random.below(stop.len())];
            pair.reply(Value::Array(content), stop);
            *ended = stop != "toolUse";
        }
        7 | 8 => {
            pair.said(&format!("findneedle again {n}"));
            if std::mem::take(ended) {
                open.clear();
            }
        }
        9 => pair.add(
            "compaction",
            json!({"summary":"s","tokensBefore":9,"usage":{"input":4}}),
        ),
        10 => pair.add(
            "custom_message",
            json!({"customType":"c","content":"a note".repeat(99),"display":true}),
        ),
        11 => {
            let message =
                json!({"role":"bashExecution","command":"python x.py","output":"a","exitCode":0});
            pair.add("message", json!({"message":message}));
        }
        12 => pair.add("model_change", json!({"provider":"p","modelId":"m-2"})),
        _ => pair.add("usage", json!({"usage":{"input":2,"output":1}})),
    }
}

#[tokio::test]
async fn a_growing_session_is_indexed_like_a_whole_one() {
    let mut pair = Pair::new();
    pair.children();
    pair.begin(270_000);
    for n in 0..12 {
        pair.said(&format!("before {n}"));
    }
    pair.index(0).await;
    let mut random = Random(321);
    let (mut open, mut ended) = (Vec::new(), false);
    for step in 1..=90 {
        for _ in 0..=random.below(3) {
            go_on(&mut pair, &mut random, &mut open, &mut ended);
        }
        if step % 7 == 0 {
            // Pi writes on while the scan before is still at work.
            let mut synced = [
                pair.scan(&pair.cores[0]).await,
                pair.scan(&pair.cores[1]).await,
            ];
            go_on(&mut pair, &mut random, &mut open, &mut ended);
            for (core, synced) in pair.cores.iter().zip(&mut synced) {
                pair.drain(core, synced).await.unwrap();
            }
            pair.compare(&format!("between {step}"));
        }
        pair.index(step).await;
    }
    assert_eq!(pair.grown(), 90 + 90 / 7);
    let links: usize = pair.cores[1].store.pi_rows()[5].len();
    assert!(links > 3, "the commands started {links} sessions");
}

#[tokio::test]
async fn whatever_does_not_follow_is_read_whole() {
    let mut pair = Pair::new();
    pair.begin(270_000);
    pair.index(0).await;
    pair.command("job", "codex exec findneedle");
    pair.index(1).await;
    assert_eq!(pair.grown(), 1);
    // Every case is followed by a record that can be read alone again.
    let mut step = 1;
    for case in 0..8 {
        let before = pair.grown();
        match case {
            0 => pair.under(
                Some("r1".into()),
                "message",
                json!({"message":{"role":"user","content":"findneedle instead","timestamp":AT + 7}}),
            ),
            1 => pair.add("session_info", json!({"name":"findneedle renamed"})),
            2 => {
                pair.command("twice", "codex exec findneedle");
                pair.index(100).await;
                pair.result("twice", json!([text("ok")]), false);
                pair.index(101).await;
                assert_eq!(pair.grown(), before + 2);
                pair.result("twice", json!([text("codex:batch-1")]), false);
            }
            3 => pair.command("twice", "codex exec findneedle"),
            // The output of a command that went on in the background comes with a later call.
            4 => {
                pair.command("back", "codex exec findneedle");
                let running = "Command running in background with ID: shell-1";
                pair.result("back", json!([text(running)]), false);
                pair.index(100).await;
                assert_eq!(pair.grown(), before + 1);
                pair.reply(
                    json!([tool("ask", "bash_output", json!({"bash_id":"shell-1"}))]),
                    "toolUse",
                );
                pair.result("ask", json!([text("session id: batch-2")]), false);
            }
            // The same length and the same end, but another start.
            5 => {
                let mut bytes = fs::read(&pair.file).unwrap();
                let at = memchr::memmem::find(&bytes, b"findneedle").unwrap();
                bytes[at] = b'b';
                fs::write(&pair.file, &bytes).unwrap();
                pair.said("findneedle after it");
            }
            // Written anew, and shorter than before.
            6 => pair.begin(268_000),
            _ => {
                pair.add("model_change", json!({"modelId":"m"}));
                let core = &pair.cores[1];
                core.store.reject_pi(true);
                let mut synced = pair.scan(core).await;
                assert!(pair.drain(core, &mut synced).await.is_err());
                core.store.reject_pi(false);
            }
        }
        let before = pair.grown();
        step += 1;
        pair.index(step).await;
        assert_eq!(pair.grown(), before, "case {case} was read whole");
        if case == 3 {
            // Two calls have one id, so nothing follows until the second one has ended.
            pair.result("twice", json!([text("ok")]), false);
            pair.reply(json!([text("findneedle done")]), "stop");
            pair.index(step + 100).await;
            assert_eq!(pair.grown(), before);
        }
        // Case 4 stays so: the two calls belong together.
        let follows = case != 4;
        for _ in 0..3 {
            step += 1;
            pair.said(&format!("findneedle {step}"));
            pair.index(step).await;
        }
        assert!(pair.grown() >= before + 2 * usize::from(follows), "{case}");
        if case == 4 {
            assert_eq!(pair.grown(), before);
            pair.begin(270_000);
            pair.index(step).await;
        }
    }
    pair.write("{\"type\":\"message\"");
    pair.index(step + 1).await;
    fs::remove_file(&pair.file).unwrap();
    pair.index(step + 2).await;
}

#[tokio::test]
async fn a_session_stays_listed_while_its_file_says_nothing() {
    let mut pair = Pair::new();
    pair.begin(100);
    pair.index(0).await;
    let core = &pair.cores[1];
    let listed = || core.store.get("pi:x").unwrap().is_some();
    // Such a time cannot be told from one that is missing.
    let file = fs::File::options().write(true).open(&pair.file).unwrap();
    file.set_modified(std::time::UNIX_EPOCH - Duration::from_secs(60))
        .unwrap();
    drop(file);
    pair.scan(core).await;
    assert!(listed());
    fs::remove_file(&pair.file).unwrap();
    pair.scan(core).await;
    assert!(!listed());
}

#[tokio::test]
async fn an_open_session_is_not_indexed_from_its_file() {
    let mut pair = Pair::new();
    pair.begin(270_000);
    pair.index(0).await;
    let rolled_back = |pair: &Pair, value: bool| {
        let change = |state: &mut crate::home::State| {
            let thread = state.threads.entry("pi:x".into()).or_default();
            thread.history_rolled_back = value;
        };
        pair.cores[1].home.change_state(change).unwrap();
    };
    rolled_back(&pair, true);
    pair.command("one", "codex exec findneedle");
    let mut synced = pair.scan(&pair.cores[1]).await;
    pair.drain(&pair.cores[1], &mut synced).await.unwrap();
    rolled_back(&pair, false);
    pair.cores[1].open_thread("pi:x", None).await.unwrap();
    pair.result("one", json!([text("ok")]), false);
    let mut synced = pair.scan(&pair.cores[1]).await;
    pair.drain(&pair.cores[1], &mut synced).await.unwrap();
    assert_eq!(pair.grown(), 0);
}

#[tokio::test]
#[ignore = "release comparison of whole reads and new records"]
async fn pi_times() {
    let mut pair = Pair::new();
    pair.begin(100);
    for n in 0..400 {
        pair.command(&format!("job{n}"), "codex exec findneedle");
        pair.result(
            &format!("job{n}"),
            json!([text(&"o".repeat(70_000))]),
            false,
        );
    }
    pair.index(0).await;
    println!("{} bytes", fs::metadata(&pair.file).unwrap().len());
    for step in 1..=9 {
        pair.command(&format!("more{step}"), "codex exec findneedle");
        pair.result(
            &format!("more{step}"),
            json!([text(&"o".repeat(1024))]),
            false,
        );
        println!("whole, grown: {:?}", pair.index(step).await);
    }
    assert_eq!(pair.grown(), 9);
}

/// The newest records of real sessions, added again one by one to a copy of the ones before. It
/// prints sizes, counts and times, and leaves nothing behind.
#[tokio::test]
#[ignore = "copies the large sessions of the folder named by ARCO_PERF_PI"]
async fn real_pi_sessions_grow_alike() {
    let folder = std::path::PathBuf::from(std::env::var_os("ARCO_PERF_PI").unwrap());
    let steps: usize = std::env::var("ARCO_PERF_STEPS").map_or(60, |steps| steps.parse().unwrap());
    let mut files = arco_agent_pi::session_files(&folder).unwrap();
    files.retain(|file| fs::metadata(file).is_ok_and(|data| data.len() > 300 * 1024));
    files.sort_by_key(|file| std::cmp::Reverse(fs::metadata(file).unwrap().len()));
    for (at, source) in files.iter().enumerate() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("sessions");
        fs::create_dir(&folder).unwrap();
        let bytes = fs::read(source).unwrap();
        let ends: Vec<_> = memchr::memchr_iter(b'\n', &bytes)
            .map(|end| end + 1)
            .collect();
        let known = ends.len().saturating_sub(steps + 1);
        let file = folder.join("time_x.jsonl");
        fs::write(&file, &bytes[..ends[known]]).unwrap();
        let pair = Pair::over(root, file);
        pair.index(0).await;
        let mut times = Vec::new();
        for (step, end) in ends[known..].windows(2).enumerate() {
            pair.write(std::str::from_utf8(&bytes[end[0]..end[1]]).unwrap());
            times.push(
                pair.index(step + 1)
                    .await
                    .map(|time| time.as_secs_f64() * 1000.),
            );
        }
        let median = |at: usize| {
            let mut times: Vec<_> = times.iter().map(|times| times[at]).collect();
            times.sort_by(f64::total_cmp);
            times.get(times.len() / 2).copied().unwrap_or_default()
        };
        println!(
            "file {at}: {:.1} MB, {} records, {} of {} steps from the new records, whole {:.2} ms, grown {:.2} ms",
            bytes.len() as f64 / 1e6,
            ends.len(),
            pair.grown(),
            times.len(),
            median(0),
            median(1)
        );
    }
}
