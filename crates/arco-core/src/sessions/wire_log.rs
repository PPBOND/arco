use super::{
    Arc, Core, Result, Session, Thread, ThreadRawParams, ThreadRawResult, page_limit,
    raw_prefix_len,
};
use crate::home::RawSave;

impl Thread {
    pub(super) fn raw_page(
        core: &Core,
        session: Option<Arc<dyn Session>>,
        params: ThreadRawParams,
    ) -> Result<ThreadRawResult> {
        let limit = page_limit(params.limit, 500, 5000);
        let (mut entries, cursor, append, retained) = if let Some(session) = session {
            let page = session
                .wire_log()
                .read_page(params.cursor.as_deref(), limit);
            (
                page.entries,
                Some(page.cursor),
                page.append,
                Some(page.retained as u32),
            )
        } else {
            (core.home.read_raw(&params.thread_id)?, None, false, None)
        };
        let prefix_len = if append {
            None
        } else {
            let prefix = raw_prefix_len(&entries);
            entries.drain(
                prefix..prefix.max(entries.len().saturating_sub(limit.saturating_sub(prefix))),
            );
            Some(prefix as u32)
        };
        Ok(ThreadRawResult {
            entries,
            cursor,
            append: Some(append),
            prefix_len,
            retained,
        })
    }

    pub(super) async fn persist_log(
        &self,
        core: &Arc<Core>,
        id: &str,
        session: Arc<dyn Session>,
        generation: u64,
        periodic: bool,
    ) -> bool {
        let core = core.clone();
        let id = id.to_owned();
        let saved = self.raw_save.clone();
        tokio::task::spawn_blocking(move || {
            let mut saved = if periodic {
                let Ok(saved) = saved.try_lock() else {
                    return false;
                };
                saved
            } else {
                saved.lock().unwrap()
            };
            Self::write_log(&core, &id, &session, generation, &mut saved, !periodic)
        })
        .await
        .unwrap_or(false)
    }
    pub(super) fn write_log(
        core: &Core,
        id: &str,
        session: &Arc<dyn Session>,
        generation: u64,
        saved: &mut RawSave,
        end: bool,
    ) -> bool {
        if generation < saved.generation {
            return true;
        }
        if let Err(error) = core.home.save_raw(id, &session.wire_log(), saved, end) {
            core.home.log(&format!("Wire log write failed: {error}"));
            return false;
        }
        saved.generation = generation;
        true
    }
}
