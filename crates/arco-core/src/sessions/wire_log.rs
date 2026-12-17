use super::{
    Arc, Core, Result, Session, Thread, ThreadRawParams, ThreadRawResult, page_limit,
    raw_prefix_len,
};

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
        let order = self.raw_generation.clone();
        tokio::task::spawn_blocking(move || {
            let mut previous = if periodic {
                let Ok(previous) = order.try_lock() else {
                    return false;
                };
                previous
            } else {
                order.lock().unwrap()
            };
            Self::write_log(&core, &id, &session, generation, &mut previous)
        })
        .await
        .unwrap_or(false)
    }
    pub(super) fn write_log(
        core: &Core,
        id: &str,
        session: &Arc<dyn Session>,
        generation: u64,
        previous: &mut u64,
    ) -> bool {
        if generation < *previous {
            return true;
        }
        if let Err(error) = core.home.write_raw(id, &session.wire_log().snapshot()) {
            core.home.log(&format!("Wire log write failed: {error}"));
            return false;
        }
        *previous = generation;
        true
    }
}
