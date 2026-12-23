mod batches;
mod cache;
mod cancellation;
mod formats;
mod incremental;
mod links;
mod refusals;
mod search;

use super::*;
use arco_proto::ThreadSource;

const EVERYTHING: SearchScope<'static> = SearchScope {
    agent: None,
    parent: None,
    include_internal: true,
    titles_only: false,
    interactive: false,
    post_filter: true,
};

/// The number of message rows a thread's stored range covers.
fn range_rows(conn: &Connection, id: &str) -> u32 {
    conn.query_row(
        "SELECT coalesce(last_message-first_message+1,0) FROM threads WHERE id=?1",
        [id],
        |row| row.get(0),
    )
    .unwrap()
}

fn batch_thread(index: usize) -> ThreadSummary {
    crate::service::summary(
        "codex",
        arco_agent_api::SessionRecord {
            native_id: format!("batch-{index}"),
            title: format!("Batch title {index}"),
            preview: None,
            cwd: None,
            created_at: None,
            updated_at: 10 + index as i64,
            source: ThreadSource::Cli,
            origin: None,
            model: None,
            resumable: true,
            parent_native_id: None,
            internal: false,
        },
    )
}

fn batch_projection(thread: &ThreadSummary) -> Projection {
    Projection {
        messages: vec![
            IndexedMessage {
                item_id: format!("{}:a", thread.native_id),
                text: format!("Shared wording for {}", thread.native_id),
            },
            IndexedMessage {
                item_id: format!("{}:b", thread.native_id),
                text: "滚动条 timeline".into(),
            },
        ],
        prompt: Some(format!("Prompt {}", thread.native_id)),
        ..Projection::default()
    }
}

fn native_marks(threads: &[ThreadSummary]) -> Vec<NativeMark> {
    threads
        .iter()
        .map(|thread| NativeMark {
            thread: thread.clone(),
            hint: None,
            mark: format!("native-{}", thread.native_id),
            title: thread.title.clone(),
        })
        .collect()
}

fn indexed_histories(threads: &[ThreadSummary]) -> Vec<IndexedHistory> {
    threads
        .iter()
        .map(|thread| IndexedHistory {
            thread: thread.clone(),
            mark: format!("indexed-{}", thread.native_id),
            projection: batch_projection(thread),
            usage: arco_proto::ThreadUsage::default(),
            title: thread.title.clone(),
        })
        .collect()
}

type SearchRows = Vec<(String, Option<String>, String)>;

fn search_rows(index: &Index, query: &str) -> SearchRows {
    index
        .search(query, 50, "{}", EVERYTHING, |_| true)
        .unwrap()
        .into_iter()
        .map(|hit| (hit.thread.id, hit.item_id, hit.snippet))
        .collect()
}
