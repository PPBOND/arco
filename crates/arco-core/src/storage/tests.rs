mod batches;
mod cache;
mod call_diff;
mod cancellation;
mod formats;
mod incremental;
mod last_turn;
mod links;
mod refusals;
mod search;

#[cfg(feature = "pi")]
impl Index {
    pub(crate) fn pi_rows(&self) -> Vec<Vec<String>> {
        let conn = self.0.lock().unwrap();
        [
            "SELECT json_array(id,summary,prompt,mark,indexed) FROM threads ORDER BY id",
            "SELECT json_array(rowid,thread,title,body) FROM messages ORDER BY rowid",
            "SELECT json_array(row_id,item) FROM message_items ORDER BY row_id",
            "SELECT json_array(parent,call,target,evidence) FROM calls ORDER BY parent,call",
            "SELECT json_array(child,parent,call) FROM call_sessions ORDER BY child,parent,call",
            "SELECT json_array(child,parent,data) FROM links ORDER BY child",
            "SELECT json_array(thread,usage) FROM thread_usage ORDER BY thread",
        ]
        .map(|sql| collect(&mut conn.prepare(sql).unwrap(), [], |r| r.get(0)).unwrap())
        .to_vec()
    }

    pub(crate) fn reject_pi(&self, reject: bool) {
        self.0.lock().unwrap().execute_batch(if reject {
            "CREATE TEMP TRIGGER fail_pi BEFORE UPDATE OF indexed ON threads BEGIN SELECT RAISE(ABORT,'injected');END"
        }else{"DROP TRIGGER fail_pi"}).unwrap();
    }
}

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
            indexed: false,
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
