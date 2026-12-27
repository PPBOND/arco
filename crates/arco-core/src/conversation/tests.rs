mod admission;
mod budgets;
mod coverage;
mod delivery;
mod dispatch;
mod excerpts;
mod handoff;
mod originals;
#[cfg(feature = "codex")]
mod paging;
mod receipts;
mod recovery;
mod takeover;
mod usage;

use super::*;
use super::{
    accounting::repair_dispatch,
    prefix::PrefixProof,
    retained::{capture_history, handoff, retained_history},
};
use arco_proto::{Item, StopReason, TokenUsage};

fn snapshot() -> ThreadOpenResult {
    ThreadOpenResult {
        thread: crate::sessions::new_summary("codex", "a", "first".into(), None),
        items: vec![],
        options: vec![],
        commands: vec![],
        queue: vec![],
        pending_requests: vec![],
        has_more: false,
        seq: 0,
        usage: Default::default(),
    }
}

fn user(n: u64, text: &str) -> Item {
    Item {
        id: n.to_string(),
        ordinal: n,
        ts: None,
        turn_id: Some(n.to_string()),
        kind: ItemKind::user(vec![ContentBlock::Text { text: text.into() }]),
    }
}

fn journal() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    schema(&db).unwrap();
    db.execute_batch(
        "INSERT INTO route(root,active) VALUES('a','a');
            INSERT INTO member VALUES('a','a','A'),('b','a','B');",
    )
    .unwrap();
    db
}

fn operation(db: &Connection, key: &str, phase: &str) -> i64 {
    db.execute(
        "INSERT INTO operation(receipt, root, source, target, agent, model,
                fingerprint, phase, created, estimate, reserved)
                VALUES(?1,'a','a','b','B',?1,'h',?2,0,20,100)",
        params![key, phase],
    )
    .unwrap();
    db.last_insert_rowid()
}
