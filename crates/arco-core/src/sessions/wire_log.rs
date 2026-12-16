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

    pub(super) fn persist_log(
        &self,
        core: &Core,
        id: &str,
        session: &Arc<dyn Session>,
        generation: u64,
    ) -> bool {
        let mut previous = self.raw_generation.lock().unwrap();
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
