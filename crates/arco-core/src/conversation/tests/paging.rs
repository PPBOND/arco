//! Earlier messages of a long Codex conversation that the user went on with in another account.
use super::*;
use crate::{home::Home, registry::Registry};
use arco_proto::{
    conversation::{TimelinePage, TimelineRequest},
    rpc::{ThreadItemsParams, ThreadItemsResult},
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const OLD: &str = "01a30000-0000-7000-8000-000000000001";
const NEW: &str = "01a30000-0000-7000-8000-000000000002";
/// The time of the first line. Codex writes one every second.
const BEGAN: i64 = 1_798_102_800_000;

/// How Codex keeps a conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kept {
    /// A file of whole items, and a store with the same items that Codex prepared from it.
    Prepared,
    /// The same file, of which Codex has prepared nothing.
    Unprepared,
    /// A file of an older version, which holds only events.
    Events,
}

/// What a conversation holds. The sizes repeat, so two of the same shape are the same.
#[derive(Clone, Copy)]
struct Shape {
    turns: usize,
    steps: usize,
    /// Commands print up to this much, and most of them far less.
    output: usize,
    /// Every so many turns the user shows a picture of this size.
    picture: (usize, usize),
}

/// 90 MB in 9,750 lines, of which some have 2 to 3 MB.
const LONG: Shape = Shape {
    turns: 50,
    steps: 30,
    output: 118_000,
    picture: (12, 2_800_000),
};

struct Writer {
    file: BufWriter<File>,
    store: Option<Connection>,
    id: String,
    kept: Kept,
    lines: i64,
    bytes: u64,
    items: usize,
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap()
}

/// Lines as a compiler or a search prints them.
fn printed(seed: usize, bytes: usize) -> String {
    let mut text = String::with_capacity(bytes + 100);
    let mut line = seed;
    while text.len() < bytes {
        line = line.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        let (file, at) = (line % 97, line % 1_000);
        text.push_str(&format!(
            "src/module_{file}/part.rs:{at}:    let value = \"{line:x}\"; // step {seed}\n"
        ));
    }
    text
}

fn picture(seed: usize, bytes: usize) -> String {
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut at = seed;
    let data = (0..bytes).map(|_| {
        at = at.wrapping_mul(1_103_515_245).wrapping_add(12_345) & 0x7fff_ffff;
        letters[(at >> 12) % 64] as char
    });
    data.collect()
}

impl Writer {
    fn new(folder: &Path, id: &str, kept: Kept) -> Self {
        let sessions = folder.join("sessions/2026/12/24");
        fs::create_dir_all(&sessions).unwrap();
        let path = sessions.join(format!("rollout-2026-12-24T09-00-00-{id}.jsonl"));
        let state = Connection::open(folder.join("state_5.sqlite")).unwrap();
        state
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS threads(id TEXT PRIMARY KEY, rollout_path TEXT,
                    source TEXT, title TEXT, updated_at_ms INTEGER);",
            )
            .unwrap();
        state
            .execute(
                "INSERT INTO threads VALUES (?1,?2,'cli','Long',1000)",
                params![id, path.to_string_lossy()],
            )
            .unwrap();
        let store = (kept != Kept::Events).then(|| {
            let store = Connection::open(folder.join("thread_history_1.sqlite")).unwrap();
            store
                .execute_batch(
                    "PRAGMA journal_mode=WAL;
                     CREATE TABLE IF NOT EXISTS thread_items(thread_id TEXT, turn_id TEXT,
                        item_id TEXT, rollout_ordinal INTEGER, created_at_ms INTEGER,
                        item_json TEXT, item_type TEXT, updated_at_ordinal INTEGER,
                        started_at_ms INTEGER, completed_at_ms INTEGER,
                        PRIMARY KEY(thread_id, turn_id, item_id));
                     CREATE UNIQUE INDEX IF NOT EXISTS item_pages
                        ON thread_items(thread_id, rollout_ordinal);
                     CREATE TABLE IF NOT EXISTS thread_turns(thread_id TEXT, turn_id TEXT,
                        rollout_ordinal INTEGER, status TEXT, error_json TEXT, started_at INTEGER,
                        completed_at INTEGER, duration_ms INTEGER, rollout_byte_offset INTEGER,
                        rollout_end_ordinal INTEGER, PRIMARY KEY(thread_id, turn_id));
                     CREATE TABLE IF NOT EXISTS thread_history_projection_state(
                        thread_id TEXT PRIMARY KEY, next_rollout_byte_offset INTEGER,
                        next_rollout_ordinal INTEGER, items_revision TEXT,
                        items_revision_byte_offset INTEGER);
                     BEGIN",
                )
                .unwrap();
            store
        });
        let mut writer = Self {
            file: BufWriter::new(File::create(path).unwrap()),
            store: store.filter(|_| kept == Kept::Prepared),
            id: id.to_owned(),
            kept,
            lines: 0,
            bytes: 0,
            items: 0,
        };
        let mode = if kept == Kept::Events {
            "legacy"
        } else {
            "paginated"
        };
        let rules = quoted(&printed(1, 20_000));
        writer.line(
            "session_meta",
            &format!(
                r#"{{"id":"{id}","source":"cli","history_mode":"{mode}","base_instructions":{rules}}}"#
            ),
        );
        writer
    }

    /// Codex writes the time, the number and the kind of a line before its contents.
    fn line(&mut self, kind: &str, payload: &str) -> i64 {
        let line = self.lines;
        let number = match self.kept {
            Kept::Events => String::new(),
            _ => format!(r#""ordinal":{line},"#),
        };
        let (hour, minute, second) = (9 + line / 3600, line / 60 % 60, line % 60);
        let text = format!(
            r#"{{"timestamp":"2026-12-24T{hour:02}:{minute:02}:{second:02}.000Z",{number}"type":"{kind}","payload":{payload}}}"#
        );
        writeln!(self.file, "{text}").unwrap();
        self.lines += 1;
        self.bytes += text.len() as u64 + 1;
        line
    }

    /// `prepared` is the item as the store has it, and `event` what older versions wrote.
    fn item(&mut self, turn: &str, id: &str, whole: &str, prepared: &str, event: &str) {
        self.items += 1;
        if self.kept == Kept::Events {
            self.line("event_msg", event);
            return;
        }
        let thread = &self.id;
        let payload = format!(
            r#"{{"type":"item_completed","thread_id":"{thread}","turn_id":"{turn}","item":{whole},"completed_at_ms":1000}}"#
        );
        let line = self.line("event_msg", &payload);
        if let Some(store) = &self.store {
            let kind: Value = serde_json::from_str(prepared).unwrap();
            store
                .prepare_cached("INSERT INTO thread_items VALUES (?1,?2,?3,?4,?7,?5,?6,?4,NULL,?7)")
                .unwrap()
                .execute(params![
                    self.id,
                    turn,
                    id,
                    line,
                    prepared,
                    kind["type"].as_str(),
                    BEGAN + line * 1000
                ])
                .unwrap();
        }
    }

    fn message(&mut self, turn: &str, id: &str, text: &str, picture: Option<&str>) {
        let words = quoted(text);
        let model = picture.map_or(String::new(), |data| {
            format!(r#",{{"type":"input_image","image_url":"data:image/png;base64,{data}"}}"#)
        });
        self.line(
            "response_item",
            &format!(
                r#"{{"type":"message","role":"user","content":[{{"type":"input_text","text":{words}}}{model}]}}"#
            ),
        );
        let part = |name: &str| {
            picture.map_or(String::new(), |data| {
                format!(r#",{{"type":"image","{name}":"data:image/png;base64,{data}"}}"#)
            })
        };
        let images = picture.map_or(String::new(), |data| {
            format!(r#""data:image/png;base64,{data}""#)
        });
        self.item(
            turn,
            id,
            &format!(
                r#"{{"type":"UserMessage","id":"{id}","content":[{{"type":"text","text":{words}}}{}]}}"#,
                part("image_url")
            ),
            &format!(
                r#"{{"type":"userMessage","id":"{id}","content":[{{"type":"text","text":{words}}}{}]}}"#,
                part("url")
            ),
            &format!(r#"{{"type":"user_message","message":{words},"images":[{images}]}}"#),
        );
    }

    fn answer(&mut self, turn: &str, id: &str, text: &str) {
        let words = quoted(text);
        self.line(
            "response_item",
            &format!(
                r#"{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":{words}}}]}}"#
            ),
        );
        self.item(
            turn,
            id,
            &format!(
                r#"{{"type":"AgentMessage","id":"{id}","content":[{{"type":"Text","text":{words}}}]}}"#
            ),
            &format!(r#"{{"type":"agentMessage","id":"{id}","text":{words}}}"#),
            &format!(r#"{{"type":"agent_message","message":{words}}}"#),
        );
    }

    /// One look of the model at the project: it thinks, runs a command and reads what that printed.
    fn step(&mut self, turn: &str, step: usize, output: usize) {
        let seed = self.lines as usize;
        let sealed = picture(seed, 2_500);
        self.line(
            "response_item",
            &format!(r#"{{"type":"reasoning","summary":[],"encrypted_content":"{sealed}"}}"#),
        );
        let id = format!("{turn}-r{step}");
        let thought = quoted(&format!("**Looking at part {step}**"));
        self.item(
            turn,
            &id,
            &format!(
                r#"{{"type":"Reasoning","id":"{id}","summary_text":[{thought}],"raw_content":[]}}"#
            ),
            &format!(r#"{{"type":"reasoning","id":"{id}","summary":[{thought}],"content":[]}}"#),
            &format!(r#"{{"type":"agent_reasoning","text":{thought}}}"#),
        );
        let id = format!("{turn}-c{step}");
        let script = quoted(&format!("rg -n value_{seed} src"));
        self.line(
            "response_item",
            &format!(
                r#"{{"type":"function_call","name":"exec_command","call_id":"{id}","arguments":{script}}}"#
            ),
        );
        // Most commands print little, and one in ten a lot.
        let bytes = match seed / 6 % 10 {
            0 => output,
            1..=3 => output / 5,
            _ => output / 40,
        };
        let text = quoted(&printed(seed, bytes));
        self.line(
            "response_item",
            &format!(r#"{{"type":"function_call_output","call_id":"{id}","output":{text}}}"#),
        );
        let line = quoted(&format!("bash -c 'rg -n value_{seed} src'"));
        let words = format!(r#"["bash","-c",{script}]"#);
        let cwd = quoted(&std::env::temp_dir().join("work").to_string_lossy());
        self.item(
            turn,
            &id,
            &format!(
                r#"{{"type":"CommandExecution","id":"{id}","command":{words},"cwd":{cwd},"status":"completed","aggregated_output":{text},"exit_code":0}}"#
            ),
            &format!(
                r#"{{"type":"commandExecution","id":"{id}","command":{line},"cwd":{cwd},"status":"completed","aggregatedOutput":{text},"exitCode":0}}"#
            ),
            &format!(
                r#"{{"type":"exec_command_end","call_id":"{id}","turn_id":"{turn}","command":{words},"cwd":{cwd},"aggregated_output":{text},"exit_code":0,"status":"completed"}}"#
            ),
        );
        let used = seed * 100;
        self.line(
            "event_msg",
            &format!(
                r#"{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":{used},"output_tokens":{seed}}},"last_token_usage":{{"input_tokens":{used},"output_tokens":9}},"model_context_window":272000}}}}"#
            ),
        );
    }

    fn turn(&mut self, number: usize, shape: Shape) {
        let turn = format!("turn-{number}");
        let began = self.line(
            "event_msg",
            &format!(r#"{{"type":"task_started","turn_id":"{turn}"}}"#),
        );
        let offset = self.bytes;
        self.line(
            "turn_context",
            &format!(r#"{{"turn_id":"{turn}","cwd":"/work","model":"gpt"}}"#),
        );
        let (every, size) = shape.picture;
        let shown = (number % every == every - 1).then(|| picture(number, size - number * 1_000));
        let words = format!("Question {number}: what does part {number} do?");
        self.message(&turn, &format!("{turn}-u"), &words, shown.as_deref());
        for step in 0..shape.steps {
            self.step(&turn, step, shape.output);
            if step % 7 == 6 {
                let words = format!("Note {number}.{step}: part {step} is read.");
                self.answer(&turn, &format!("{turn}-n{step}"), &words);
            }
        }
        let words = format!("Answer {number}: {}", printed(number, 1_500));
        self.answer(&turn, &format!("{turn}-a"), &words);
        let end = self.line(
            "event_msg",
            &format!(r#"{{"type":"task_complete","turn_id":"{turn}","duration_ms":2000}}"#),
        );
        self.items += 1;
        if let Some(store) = &self.store {
            store
                .execute(
                    "INSERT INTO thread_turns VALUES (?1,?2,?3,'completed',NULL,1,?6,2000,?4,?5)",
                    params![self.id, turn, began, offset, end, BEGAN / 1000 + end],
                )
                .unwrap();
        }
    }

    fn finish(mut self) -> (u64, i64, usize) {
        self.file.flush().unwrap();
        if let Some(store) = &self.store {
            store
                .execute(
                    "INSERT INTO thread_history_projection_state VALUES (?1,?2,?3,'one',?2)",
                    params![self.id, self.bytes, self.lines],
                )
                .unwrap();
            store.execute_batch("COMMIT").unwrap();
        }
        (self.bytes, self.lines, self.items)
    }
}

/// Two accounts of Codex, with the earlier part of the conversation in the first one.
struct Accounts {
    root: PathBuf,
    old: String,
    new: String,
}

impl Accounts {
    fn at(root: &Path) -> Self {
        // As Arco names a folder, which is also how SQLite can open what is in it.
        let root = root.canonicalize().map(crate::files::display_path);
        let root = root.unwrap();
        let harness = crate::registry::accounts::harness("codex").unwrap();
        fs::create_dir_all(root.join("second")).unwrap();
        let second = harness.agent_id(&root.join("second")).unwrap();
        Self {
            root,
            old: format!("codex:{OLD}"),
            new: format!("{second}:{NEW}"),
        }
    }

    fn write(&self, kept: Kept, shape: Shape) -> (u64, i64, usize) {
        let mut old = Writer::new(&self.root.join("first"), OLD, kept);
        (0..shape.turns).for_each(|turn| old.turn(turn, shape));
        let mut new = Writer::new(&self.root.join("second"), NEW, kept);
        let short = Shape {
            output: 4_000,
            ..shape
        };
        (0..2).for_each(|turn| new.turn(turn, short));
        new.finish();
        old.finish()
    }

    /// Nothing starts these agents, so only their files tell.
    fn core(&self) -> Arc<Core> {
        let home = Home::open(self.root.join(".arco"), self.root.clone()).unwrap();
        let missing = self.root.join("missing.exe");
        let agent = |folder: &str| {
            json!({"enabled": true, "binaryPath": missing,
                "env": {"CODEX_HOME": self.root.join(folder)}})
        };
        let second = self.new.split_once(':').unwrap().0;
        let config = json!({"agents": {"codex": agent("first"), second: agent("second")}});
        let (settings, ()) = home.update_settings(config, |_, _| Ok(())).unwrap();
        let registry = Registry::from_settings(&settings, home.root()).unwrap();
        Core::new(home, registry)
    }

    /// The user went on in the second account after `last`.
    async fn switch(&self, core: &Arc<Core>, last: u64, noted: i64) {
        let (old, new) = (self.old.clone(), self.new.clone());
        let second = new.split_once(':').unwrap().0.to_owned();
        core.ledger(move |db| {
            db.execute(
                "INSERT INTO route(root,active,revision) VALUES(?1,?2,1)",
                params![old, new],
            )
            .unwrap();
            for (thread, agent) in [(&old, "codex"), (&new, second.as_str())] {
                db.execute(
                    "INSERT INTO member VALUES(?1,?2,?3)",
                    params![thread, old, agent],
                )
                .unwrap();
            }
            db.execute(
                "INSERT INTO segment(root,thread,first,last,model,created)
                 VALUES(?1,?1,0,?3,'gpt',1),(?1,?2,0,NULL,'gpt',?4)",
                params![old, new, last, noted],
            )
            .unwrap();
            Ok(())
        })
        .await
        .unwrap();
        for id in [&self.old, &self.new] {
            core.remember_member(id.clone()).await.unwrap();
        }
    }

    async fn timeline(&self, core: &Arc<Core>, after: Option<&TimelinePage>) -> TimelinePage {
        let request = TimelineRequest {
            thread_id: self.new.clone(),
            revision: after.map(|page| page.revision),
            segment: after.and_then(|page| page.next),
            before: after.and_then(|page| page.page.before),
            bounds_only: None,
        };
        core.timeline_page(request).await.unwrap().unwrap()
    }

    async fn items(&self, core: &Arc<Core>, before: u64, limit: u32) -> ThreadItemsResult {
        core.thread_page(ThreadItemsParams {
            thread_id: self.old.clone(),
            before,
            limit: Some(limit),
            snapshot_seq: None,
            defer_terminal_output: Some(true),
            defer_images: None,
        })
        .await
        .unwrap()
    }
}

const WAYS: [Kept; 3] = [Kept::Prepared, Kept::Unprepared, Kept::Events];

/// 3 MB, so that a page is a small part of it.
const SHORT: Shape = Shape {
    turns: 24,
    steps: 6,
    output: 60_000,
    picture: (5, 80_000),
};

/// The rows that the timeline shows of some items.
fn rows(items: &[Item]) -> Vec<(String, String)> {
    let row = |role: &str, text: &str| (role.to_owned(), text.chars().take(4096).collect());
    let rows = items.iter().filter_map(|item| match &item.kind {
        ItemKind::UserMessage { content, .. } => match &content[0] {
            ContentBlock::Text { text } => Some(row("User", text)),
            other => panic!("{other:?}"),
        },
        ItemKind::AgentMessage { text, .. } => Some(row("Assistant", text)),
        _ => None,
    });
    rows.collect()
}

/// Whether the conversation is open or not, the user sees the same earlier messages, up to where
/// the ledger says that the other account took over. That counts the items of a whole read.
#[tokio::test(flavor = "multi_thread")]
async fn earlier_pages_are_those_of_a_whole_read() {
    for kept in WAYS {
        let root = tempfile::tempdir().unwrap();
        let accounts = Accounts::at(root.path());
        accounts.write(kept, SHORT);
        let core = accounts.core();
        core.refresh_history().await;
        let whole = |defer: bool| {
            let (core, old) = (core.clone(), accounts.old.clone());
            async move {
                let thread = core.thread(&old).await.unwrap();
                let page = thread.items(u64::MAX, Some(2000), None, defer).unwrap();
                core.sessions.forget(&old);
                assert!(!page.has_more);
                page.items
            }
        };
        let (items, full) = (whole(true).await, whole(false).await);
        assert!(items.len() > 200, "{} items, {kept:?}", items.len());
        let end = items.len() - 5;
        accounts.switch(&core, end as u64 + 1, i64::MAX).await;
        for open in [false, true] {
            let held = match open {
                true => Some(core.open(&accounts.old, Some(5)).await.unwrap().1),
                false => None,
            };
            let mut page = accounts.timeline(&core, None).await;
            for end in (1..=end).rev().step_by(48) {
                let start = end.saturating_sub(48);
                let shown = page.page.rows.iter();
                let shown: Vec<_> = shown
                    .map(|row| (row.role.clone(), row.text.clone()))
                    .collect();
                assert_eq!(shown, rows(&items[start..end]), "{kept:?}, open {open}");
                let before = (start > 0).then(|| start as u64 + 1);
                assert_eq!(page.page.before, before, "{kept:?}, open {open}");
                if start > 0 {
                    page = accounts.timeline(&core, Some(&page)).await;
                }
            }
            assert_eq!(page.next, None);
            drop(held);
        }
        core.sessions.forget(&accounts.old);
        let (mut end, mut before) = (items.len(), u64::MAX);
        while end > 0 {
            let start = end.saturating_sub(70);
            let page = accounts.items(&core, before, 70).await;
            assert_eq!(page.items, items[start..end], "{kept:?}");
            assert_eq!(page.has_more, start > 0);
            (end, before) = (start, page.items[0].ordinal);
        }
        // The user opens a step, and the client asks for all that it printed.
        let long = items
            .iter()
            .position(|item| *item != full[item.ordinal as usize - 1]);
        let long = &full[long.unwrap()];
        let page = core.thread_page(ThreadItemsParams {
            thread_id: accounts.old.clone(),
            before: long.ordinal + 1,
            limit: Some(1),
            snapshot_seq: None,
            defer_terminal_output: None,
            defer_images: None,
        });
        assert_eq!(page.await.unwrap().items, std::slice::from_ref(long));
        assert!(core.sessions.get(&accounts.old).is_none());
    }
}

/// The states in which a segment can be read.
const STATES: [&str; 4] = ["whole", "a page", "closed", "restarted"];

/// Switches the account after some of the turns, and goes on in the first one later. The ledger
/// has the number of the last item, or its line as older versions noted it. `check` gets what
/// belongs to the segment, in each of the `STATES`.
async fn each_segment(check: impl AsyncFn(&Accounts, &Arc<Core>, (i64, u64), &[Item], &str)) {
    for kept in WAYS {
        let root = tempfile::tempdir().unwrap();
        let accounts = Accounts::at(root.path());
        accounts.write(kept, SHORT);
        let core = accounts.core();
        core.refresh_history().await;
        let thread = core.thread(&accounts.old).await.unwrap();
        let items = thread
            .items(u64::MAX, Some(2000), None, true)
            .unwrap()
            .items;
        drop(thread);
        accounts.switch(&core, 0, 0).await;
        drop(core);
        let name = format!("first/sessions/2026/12/24/rollout-2026-12-24T09-00-00-{OLD}.jsonl");
        let text = fs::read_to_string(accounts.root.join(name)).unwrap();
        for turns in [15, SHORT.turns] {
            let last = format!("turn-{}", turns - 1);
            let ends = |line: &str| {
                let head = &line[..line.len().min(200)];
                head.contains("task_complete") && head.contains(&format!("\"{last}\""))
            };
            let line = text.lines().position(ends).unwrap();
            let count = 1 + items
                .iter()
                .rposition(|item| item.turn_id.as_deref() == Some(&last))
                .unwrap();
            // The file of the user's own ledger had 9656 lines, and the segment ended at 9657.
            assert!(turns < SHORT.turns || line + 1 == text.lines().count());
            let mut places = vec![("number", count + 1)];
            if kept != Kept::Events {
                places.push(("line", line + 2));
            }
            for (what, place) in places {
                for state in STATES {
                    let core = accounts.core();
                    if state != "restarted" {
                        core.refresh_history().await;
                    }
                    let noted = BEGAN + line as i64 * 1000 + 500;
                    let seq = core.ledger(move |db| {
                        db.execute("UPDATE segment SET last=? WHERE last IS NOT NULL", [place])
                            .unwrap();
                        db.execute("UPDATE segment SET created=? WHERE last IS NULL", [noted])
                            .unwrap();
                        let seq = "SELECT seq FROM segment WHERE last IS NOT NULL";
                        Ok(db.query_row(seq, [], |row| row.get(0)).unwrap())
                    });
                    let seq = seq.await.unwrap();
                    let held = match state {
                        "whole" => Some(core.thread(&accounts.old).await.unwrap()),
                        "a page" => Some(core.open(&accounts.old, Some(5)).await.unwrap().1),
                        _ => None,
                    };
                    let about = format!("{kept:?}, {turns} turns by {what}, {state}");
                    let place = (seq, place as u64);
                    check(&accounts, &core, place, &items[..count], &about).await;
                    drop(held);
                }
            }
        }
    }
}

/// The desktop reads the rows of a segment.
#[tokio::test(flavor = "multi_thread")]
async fn the_timeline_shows_all_of_a_segment_and_no_more() {
    each_segment(async |accounts, core, _, items, about| {
        let mut shown = Vec::new();
        let mut page = accounts.timeline(core, None).await;
        loop {
            let rows = page.page.rows.iter();
            let mut rows: Vec<_> = rows
                .map(|row| (row.role.clone(), row.text.clone()))
                .collect();
            rows.append(&mut shown);
            shown = rows;
            if page.next.is_none() {
                break;
            }
            page = accounts.timeline(core, Some(&page)).await;
        }
        let expected = rows(items);
        assert_eq!(shown.len(), expected.len(), "{about}");
        assert_eq!(shown.first(), expected.first(), "{about}");
        assert_eq!(shown.last(), expected.last(), "{about}");
    })
    .await;
}

/// The browser gets the range of a segment and reads its items by their numbers.
#[tokio::test(flavor = "multi_thread")]
async fn the_items_of_a_segment_are_the_same_in_every_state() {
    each_segment(async |accounts, core, (seq, place), items, about| {
        let range = core.counted_range(&accounts.old, seq, (0, Some(place)));
        let (start, end) = range.await.unwrap();
        let mut shown: Vec<Item> = Vec::new();
        let mut before = end.unwrap();
        loop {
            let mut page = accounts.items(core, before, 70).await;
            page.items.retain(|item| item.ordinal >= start);
            let more = page.has_more && !page.items.is_empty();
            page.items.append(&mut shown);
            shown = page.items;
            if !more {
                break;
            }
            before = shown[0].ordinal;
        }
        assert_eq!(shown.len(), items.len(), "{about}");
        assert_eq!(shown.first(), items.first(), "{about}");
        assert_eq!(shown.last(), items.last(), "{about}");
    })
    .await;
}

/// Arco lets go of a conversation between two pages, and of a long one within seconds.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_does_not_read_the_whole_history_again() {
    for kept in WAYS {
        let root = tempfile::tempdir().unwrap();
        let accounts = Accounts::at(root.path());
        accounts.write(kept, SHORT);
        let core = accounts.core();
        core.refresh_history().await;
        accounts.switch(&core, 1_000_000, i64::MAX).await;
        let folder = accounts.root.join("first");
        let read = || crate::history::bytes_read(&folder);
        let start = read();
        core.thread(&accounts.old).await.unwrap();
        core.sessions.forget(&accounts.old);
        let whole = read() - start;
        assert!(whole > 1_000_000, "{whole} bytes, {kept:?}");
        // The first page can look for the places of all items, and that only once.
        for round in 0..2 {
            let mut page: Option<TimelinePage> = None;
            let mut count = 0;
            while page.as_ref().is_none_or(|page| page.next.is_some()) {
                let start = read();
                page = Some(accounts.timeline(&core, page.as_ref()).await);
                core.sessions.forget(&accounts.old);
                let bytes = read() - start;
                if (round, count) != (0, 0) {
                    assert!(bytes < whole / 3, "{bytes} of {whole} bytes, {kept:?}");
                }
                count += 1;
            }
            assert!(count > 3, "{count} pages");
        }
        let start = read();
        accounts.items(&core, 100, 20).await;
        core.sessions.forget(&accounts.old);
        assert!(read() - start < whole / 3, "{kept:?}");
    }
}

/// Times the first page and the ten before it. `ARCO_PERF_PAGES` names a folder for the synthetic
/// conversation, which the first run writes, how Codex keeps it (`prepared`, `unprepared` or
/// `events`), what Arco has of it (`memory`, `released`, `trimmed` or `restarted`) and how a client
/// asks (`timeline` or `items`). With `trimmed`, Arco cleans up between two pages, which it does
/// every five seconds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "release timings of a synthetic conversation of 90 MB"]
async fn paging_times() {
    let wanted = std::env::var("ARCO_PERF_PAGES").expect("folder;kept;state;route");
    let wanted: Vec<_> = wanted.split(';').collect();
    let [folder, kept, state, route] = wanted[..] else {
        panic!("folder;kept;state;route")
    };
    let root = Path::new(folder).join(kept);
    fs::create_dir_all(&root).unwrap();
    let accounts = Accounts::at(&root);
    if !accounts.root.join("ready").exists() {
        let kept = match kept {
            "prepared" => Kept::Prepared,
            "unprepared" => Kept::Unprepared,
            _ => Kept::Events,
        };
        let (bytes, lines, items) = accounts.write(kept, LONG);
        let core = accounts.core();
        core.refresh_history().await;
        accounts.switch(&core, 1_000_000, i64::MAX).await;
        fs::write(accounts.root.join("ready"), "").unwrap();
        println!("wrote {kept:?}: {bytes} bytes, {lines} lines, {items} items");
        return;
    }
    let core = accounts.core();
    if state != "restarted" {
        core.refresh_history().await;
    }
    let mut held = None;
    if state == "memory" {
        held = Some(core.open(&accounts.old, Some(50)).await.unwrap().1);
    }
    let mut times = Vec::new();
    let (mut json_ms, mut sizes, mut shown) = (0., Vec::new(), String::new());
    let mut last: Option<TimelinePage> = None;
    let mut before = u64::MAX;
    for _ in 0..11 {
        let start = Instant::now();
        let mut json = |start: Instant, text: serde_json::Result<Vec<u8>>| {
            json_ms += start.elapsed().as_secs_f64() * 1000.;
            text.unwrap()
        };
        let text = if route == "timeline" {
            let page = accounts.timeline(&core, last.as_ref()).await;
            times.push(start.elapsed().as_secs_f64() * 1000.);
            let text = json(Instant::now(), serde_json::to_vec(&page));
            last = Some(page);
            text
        } else {
            let page = accounts.items(&core, before, 200).await;
            times.push(start.elapsed().as_secs_f64() * 1000.);
            let text = json(Instant::now(), serde_json::to_vec(&page));
            before = page.items.first().map_or(0, |item| item.ordinal);
            text
        };
        sizes.push(text.len() / 1024);
        shown.push_str(&crate::sha256_hex(&text));
        if state == "trimmed" {
            core.sessions.maintenance(None, &core).await;
        }
    }
    drop(held);
    let later: Vec<_> = times[1..].iter().map(|ms| ms_text(*ms)).collect();
    println!(
        "{kept} {state} {route}: first {} ms, then {} ms; JSON {} ms a page, {sizes:?} KB, shown {}",
        ms_text(times[0]),
        later.join(" "),
        ms_text(json_ms / times.len() as f64),
        &crate::sha256_hex(shown.as_bytes())[..12]
    );
    println!("peak {}", peak());
}

fn ms_text(ms: f64) -> String {
    format!("{ms:.1}")
}

/// The most memory that this process has used, as the system tells it.
fn peak() -> String {
    if cfg!(windows) {
        let ask = format!(
            "$p = Get-Process -Id {}; '{{0:n0}} MB working set, {{1:n0}} MB committed' -f ($p.PeakWorkingSet64/1MB), ($p.PeakPagedMemorySize64/1MB)",
            std::process::id()
        );
        let told = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ask])
            .output()
            .unwrap();
        return String::from_utf8_lossy(&told.stdout).trim().to_owned();
    }
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let peak = status.lines().find(|line| line.starts_with("VmHWM"));
    peak.unwrap_or_default().to_owned()
}
