use super::*;
use crate::history::native::codex::kept::{KeptItems, brief};

/// A store of items as Codex 0.179 lays it out, with one conversation in it.
struct Store {
    conn: Connection,
    path: PathBuf,
    kept: KeptItems,
    line: i64,
    _root: tempfile::TempDir,
}

impl Store {
    fn new(items: i64) -> Self {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("thread_history_1.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE thread_items(thread_id TEXT, turn_id TEXT, item_id TEXT,
                rollout_ordinal INTEGER, created_at_ms INTEGER, item_json TEXT, item_type TEXT,
                updated_at_ordinal INTEGER DEFAULT 0, started_at_ms INTEGER, completed_at_ms INTEGER,
                PRIMARY KEY(thread_id, turn_id, item_id));
             CREATE UNIQUE INDEX pages ON thread_items(thread_id, rollout_ordinal);
             CREATE INDEX updates ON thread_items(thread_id, updated_at_ordinal);
             CREATE TABLE thread_history_projection_state(thread_id TEXT PRIMARY KEY,
                next_rollout_byte_offset INTEGER, next_rollout_ordinal INTEGER,
                items_revision TEXT, items_revision_byte_offset INTEGER);",
        )
        .unwrap();
        let mut store = Self {
            conn,
            path,
            kept: KeptItems::default(),
            line: 0,
            _root: root,
        };
        for _ in 0..items {
            store.add("s");
        }
        store
    }

    /// Adds the item that the next line of the rollout holds.
    fn add(&mut self, id: &str) {
        self.line += 1;
        let line = self.line;
        let item = match line % 5 {
            0 => json!({"type":"commandExecution","command":"codex exec abcd","status":"completed",
                "aggregatedOutput":"session id: abcd\n"}),
            1 => json!({"type":"userMessage","content":[{"type":"text","text":"abcd"},
                {"type":"image","url":"data:image/png;base64,AAAA"}]}),
            2 => json!({"type":"reasoning","summary":["abcd"],"content":[]}),
            3 => json!({"type":"imageGeneration","status":"completed","savedPath":"C:/a.png",
                "result":"A".repeat(5000)}),
            _ => json!({"type":"agentMessage","text":"abcd"}),
        };
        let kind = item["type"].as_str().unwrap().to_owned();
        let mut item = item;
        item["id"] = json!(format!("item-{line}"));
        self.conn
            .execute(
                "INSERT INTO thread_items VALUES (?1,?2,?3,?4,100,?5,?6,?4,NULL,NULL)",
                rusqlite::params![
                    id,
                    format!("turn-{}", line / 9),
                    format!("item-{line}"),
                    line,
                    item.to_string(),
                    kind
                ],
            )
            .unwrap();
        self.projected(id);
    }

    /// Changes an item with a new line.
    fn change(&mut self, id: &str, at: i64, set: &str) {
        self.line += 1;
        self.sql(&format!(
            "UPDATE thread_items SET {set}, updated_at_ordinal={}
             WHERE thread_id='{id}' AND rollout_ordinal={at}",
            self.line
        ));
        self.projected(id);
    }

    /// Codex notes how far it has read the rollout, and that items changed.
    fn projected(&self, id: &str) {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO thread_history_projection_state
                 VALUES (?1,?2,?3,hex(randomblob(16)),?2)",
                rusqlite::params![id, self.line * 100, self.line + 1],
            )
            .unwrap();
    }

    fn sql(&self, sql: &str) {
        self.conn.execute_batch(sql).unwrap();
    }

    fn read(&self, id: &str) -> Vec<(i64, ItemDraft)> {
        let span = Span::whole(id, None);
        self.kept.read(&self.conn, &self.path, &span).unwrap()
    }

    /// Reads for the index and compares that with all there is.
    fn check(&self, id: &str, when: &str) {
        let short = |items: Vec<(i64, ItemDraft)>| -> Vec<_> {
            let items = items.into_iter();
            items.map(|(line, item)| (line, brief(item))).collect()
        };
        let whole = read_span(&self.conn, None, &Span::whole(id, None), Payload::Index).unwrap();
        assert_eq!(short(self.read(id)), short(whole), "{when}");
    }

    /// Whether a read takes the item at `at` from the read before.
    fn keeps(&self, id: &str, at: i64) -> bool {
        let hidden = format!("thread_id='{id}' AND rollout_ordinal={at}");
        // The text changes, but nothing says so.
        self.sql(&format!(
            "UPDATE thread_items SET item_json=replace(item_json,'abcd','wxyz') WHERE {hidden}"
        ));
        let read = self.read(id);
        self.sql(&format!(
            "UPDATE thread_items SET item_json=replace(item_json,'wxyz','abcd') WHERE {hidden}"
        ));
        let (_, item) = read.iter().find(|(line, _)| *line == at).unwrap();
        let seen = format!("{item:?}").contains("wxyz");
        if seen {
            // What is kept now never was in the store. A new revision makes room for the truth.
            self.sql(
                "UPDATE thread_history_projection_state SET items_revision=hex(randomblob(16))",
            );
            self.read(id);
        }
        !seen
    }
}

#[test]
fn only_items_with_a_new_stamp_are_read_again() {
    let mut store = Store::new(40);
    store.check("s", "the first read");
    assert!(!store.keeps("s", 4), "nothing is kept of a single read");
    assert!(store.keeps("s", 4));
    store.add("s");
    assert!(store.keeps("s", 4));
    store.check("s", "with one more");
    store.change("s", 4, "item_json=replace(item_json,'abcd','efgh')");
    store.check("s", "an old one changed");
    assert!(store.keeps("s", 9));
    // Another revision without a stamp, as if an item had changed unseen.
    store.sql("UPDATE thread_history_projection_state SET items_revision=hex(randomblob(16))");
    assert!(!store.keeps("s", 9));
    store.line += 1;
    store.projected("s");
    assert!(!store.keeps("s", 9), "no item shows the new line");
    // An older Codex reads on in the rollout, and says nothing about its changes.
    store.check("s", "kept again");
    assert!(store.keeps("s", 9));
    store.sql("UPDATE thread_history_projection_state SET next_rollout_byte_offset=99999");
    assert!(!store.keeps("s", 9));
}

#[test]
fn every_change_shows_as_in_a_full_read() {
    let mut store = Store::new(30);
    let mut id = String::from("s");
    let mut seed = 98_765_u32;
    let mut random = move |below: i64| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        i64::from(seed >> 16) % below
    };
    store.check(&id, "first");
    store.check(&id, "second");
    for step in 0..400 {
        for _ in 0..=random(3) {
            let at = 1 + random(store.line);
            match random(12) {
                0..=3 => store.add(&id),
                4 => store.change(&id, at, "item_json=replace(item_json,'abcd','efgh')"),
                5 => store.change(&id, at, "item_json=replace(item_json,'efgh','abcd')"),
                6 => store.change(&id, at, "completed_at_ms=coalesce(completed_at_ms,1)+5"),
                7 => store.change(&id, at, "turn_id='another-'||rollout_ordinal"),
                8 => store.change(&id, at, "started_at_ms=200"),
                // What a rollback to the same file could do. Its rows go without a word.
                9 => store.sql(&format!(
                    "DELETE FROM thread_items WHERE rollout_ordinal={at}"
                )),
                10 => {
                    store.sql(&format!(
                        "UPDATE thread_items SET updated_at_ordinal=0,
                            item_json=replace(item_json,'abcd','ijkl') WHERE rollout_ordinal={at}"
                    ));
                    store.projected(&id);
                }
                _ => store.projected(&id),
            }
        }
        if step % 50 == 49 {
            // Going back gives the conversation another file, and its items another id.
            id = format!("s-{step}");
            store.sql(&format!(
                "UPDATE thread_items SET thread_id='{id}',
                    item_json=replace(item_json,'abcd','mnop')"
            ));
            store.projected(&id);
        }
        store.check(&id, &format!("step {step}"));
    }
}

#[test]
fn conversations_at_work_at_once_are_all_followed() {
    let mut store = Store::new(0);
    let ids: Vec<_> = (0..16).map(|n| format!("s{n}")).collect();
    let mut first = Vec::new();
    for id in &ids {
        // The fourth of five kinds is a message of the agent.
        store.line = store.line / 5 * 5 + 3;
        store.add(id);
        first.push(store.line);
        store.add(id);
        store.check(id, "first");
        store.check(id, "second");
    }
    for (id, at) in ids.iter().zip(&first) {
        store.add(id);
        assert!(store.keeps(id, *at), "{id}");
    }
    store.line = store.line / 5 * 5 + 3;
    store.add("one-more");
    store.check("one-more", "first");
    assert!(!store.keeps(&ids[0], first[0]), "the oldest made room");
}

#[test]
fn a_picture_takes_no_room() {
    let mut store = Store::new(3);
    let big = "A".repeat(3 * 1024 * 1024);
    for _ in 0..12 {
        store.add("s");
        let at = store.line;
        store.sql(&format!(
            "UPDATE thread_items SET item_type='userMessage', item_json=json_object('id','item-{at}',
                'type','userMessage','content',json_array(json_object('type','text','text','abcd'),
                json_object('type','image','url','data:image/png;base64,{big}')))
             WHERE rollout_ordinal={at}"
        ));
    }
    store.check("s", "first");
    store.check("s", "second");
    // 36 MB of pictures, which is more than may be kept.
    assert!(store.keeps("s", 5));
    let read = store.read("s");
    assert!(!format!("{read:?}").contains("AAAAAAAA"));
}
