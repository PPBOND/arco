//! Where the segments of a conversation begin and end, by the numbers of the items in the whole
//! history. Older versions noted the line in a file of Codex instead when only a page of the
//! conversation was open. Such a place is a higher number, so it would let in what came later.
use super::{Core, OptionalExtension, Result, internal, params};
use std::sync::Arc;

impl Core {
    /// Where a segment of `thread` begins and ends, which `noted` has as the ledger does.
    pub(super) async fn counted_range(
        self: &Arc<Self>,
        thread: &str,
        seq: i64,
        noted: (u64, Option<u64>),
    ) -> Result<(u64, Option<u64>)> {
        if !thread
            .split_once(':')
            .is_some_and(|(agent, _)| crate::history::is_codex(agent))
        {
            return Ok(noted);
        }
        // An end is noted when the next segment begins. Only a beginning that is an earlier end
        // can be a line.
        let times = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT (SELECT n.created FROM segment p
                                JOIN segment n ON n.root=p.root AND n.seq>p.seq
                             WHERE p.root=s.root AND p.thread=s.thread AND p.seq<s.seq
                                AND p.last=s.first
                             ORDER BY p.seq DESC, n.seq LIMIT 1),
                            (SELECT n.created FROM segment n WHERE n.root=s.root AND n.seq>s.seq
                             ORDER BY n.seq LIMIT 1)
                     FROM segment s WHERE s.seq=?",
                    params![seq],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(internal)
            })
            .await?;
        let (began, ended) = times.unwrap_or_default();
        let (first, last) = noted;
        let first = self.counted_place(thread, first, began).await?;
        Ok(match last {
            Some(last) => (first, Some(self.counted_place(thread, last, ended).await?)),
            None => (first, None),
        })
    }

    async fn counted_place(
        self: &Arc<Self>,
        thread: &str,
        place: u64,
        noted: Option<i64>,
    ) -> Result<u64> {
        let (Some(noted), true) = (noted, place > 1) else {
            return Ok(place);
        };
        let (core, id) = (self.clone(), thread.to_owned());
        let summary = tokio::task::spawn_blocking(move || core.store.get_catalog(&id));
        let Some(summary) = summary.await.map_err(internal)?? else {
            return Ok(place);
        };
        let number = self.number_of_line(&summary, place, noted).await;
        Ok(number.unwrap_or(place))
    }
}
