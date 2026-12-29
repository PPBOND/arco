use super::{
    Changes, HashSet, Index, IndexedHistory, Mark, NativeMark, OptionalExtension, Projection,
    Relinks, Result, ThreadParent, ThreadSource, ThreadStatus, ThreadSummary, Transaction,
    cancellable_transaction, classified, collect, decode, delete_thread_messages, dependents, get,
    internal, json, params, parent, patch_calls, patch_messages, reconcile_calls, relink, save,
    set_title, stored_history_usage, update_messages,
};
use crate::sessions::last_turn::forget_outdated;

impl Index {
    pub fn marks(&self, agent: &str) -> Result<Vec<Mark>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT id, mark, indexed FROM threads WHERE agent=?1")
            .map_err(internal)?;
        collect(&mut stmt, [agent], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
    }

    #[cfg(test)]
    pub fn mark(
        &self,
        thread: &ThreadSummary,
        hint: Option<&str>,
        mark: &str,
        title: &str,
    ) -> Result<Changes> {
        self.change(thread, Some((hint, mark)), None, title)
    }

    /// Records listed metadata for many threads in one transaction; nothing is kept if it fails.
    pub fn mark_many(&self, marks: &[NativeMark]) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            for mark in marks {
                let hint = mark
                    .thread
                    .parent
                    .as_ref()
                    .filter(|p| p.delegated)
                    .map(|p| p.thread_id.as_str())
                    .or(mark.hint.as_deref());
                let native = Some((hint, mark.mark.as_str()));
                self.write(tx, &mark.thread, native, None, &mark.title, &mut relinks)?;
                if mark.indexed {
                    let id = [&mark.thread.id];
                    tx.execute("UPDATE threads SET indexed=mark WHERE id=?1", id)
                        .map_err(internal)?;
                }
            }
            relinks.finish(tx, self.1)
        })
    }

    /// Replaces the indexed transcripts of many threads in one transaction.
    pub fn index_histories(&self, histories: &[IndexedHistory]) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            for history in histories {
                let usage =
                    (history.usage != arco_proto::ThreadUsage::default()).then_some(&history.usage);
                let projection = Some((Some(history.mark.as_str()), &history.projection, usage));
                let title = &history.title;
                self.write(tx, &history.thread, None, projection, title, &mut relinks)?;
                self.went_on(
                    tx,
                    &history.thread.id,
                    &history.projection,
                    title,
                    &mut relinks,
                )?;
            }
            relinks.finish(tx, self.1)
        })
    }

    #[cfg(test)]
    pub fn index(
        &self,
        thread: &ThreadSummary,
        mark: Option<&str>,
        projection: &Projection,
        title: &str,
    ) -> Result<Changes> {
        self.change(thread, None, Some((mark, projection, None)), title)
    }

    /// Indexes a session from what was added to it. `changes` names the calls among that and the
    /// mark of the state it was added to, and nothing is written if the index has another one.
    /// Without `changes` the history is the whole one.
    #[cfg(feature = "pi")]
    pub(crate) fn index_grown(
        &self,
        history: IndexedHistory,
        changes: Option<(HashSet<String>, String)>,
    ) -> Result<Option<Changes>> {
        let id = &history.thread.id;
        let mark = &history.mark;
        let usage = (history.usage != arco_proto::ThreadUsage::default()).then_some(&history.usage);
        let title = &history.title;
        let (calls, before) = changes.unzip();
        self.batch(|tx| {
            let current = tx
                .query_row(
                    "SELECT 1 FROM threads WHERE id=?1 AND mark=?2 AND (?3 IS NULL OR indexed=?3)
                     AND NOT EXISTS(SELECT 1 FROM attached WHERE id=?1)",
                    params![id, mark, before],
                    |_| Ok(()),
                )
                .optional()
                .map_err(internal)?;
            let Some(stored) = current.map(|()| get(tx, id)).transpose()?.flatten() else {
                return Ok(None);
            };
            let mut relinks = Relinks::default();
            let Some(calls) = calls else {
                let whole = Some((Some(mark.as_str()), &history.projection, usage));
                self.write(tx, &history.thread, None, whole, title, &mut relinks)?;
                self.went_on(tx, id, &history.projection, title, &mut relinks)?;
                return relinks.finish(tx, self.1).map(Some);
            };
            // Like the whole history, new records say nothing about the entry in the list.
            self.write(tx, &stored, None, None, title, &mut relinks)?;
            self.went_on(tx, id, &history.projection, title, &mut relinks)?;
            let delta = crate::live_index::Delta {
                partial: true,
                messages: history.projection.messages,
                prompt: history.projection.prompt.map(Some),
                calls: history.projection.calls,
                call_ids: calls,
                ..Default::default()
            };
            if !delta.messages.is_empty() {
                patch_messages(tx, id, &delta)?;
            }
            if !delta.call_ids.is_empty() {
                patch_calls(tx, id, &delta, &mut relinks)?;
            }
            if let Some(usage) = usage {
                tx.execute(
                    "INSERT OR REPLACE INTO thread_usage VALUES (?1,?2)",
                    params![id, json(usage)?],
                )
                .map_err(internal)?;
            }
            tx.execute(
                "UPDATE threads SET indexed=?2 WHERE id=?1",
                params![id, mark],
            )
            .map_err(internal)?;
            relinks.finish(tx, self.1).map(Some)
        })
    }

    pub(crate) fn index_live(
        &self,
        thread: &ThreadSummary,
        delta: &crate::live_index::Delta,
        title: &str,
    ) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            self.write(tx, thread, None, None, title, &mut relinks)?;
            let id = &thread.id;
            patch_messages(tx, id, delta)?;
            if delta.replace || !delta.call_ids.is_empty() {
                patch_calls(tx, id, delta, &mut relinks)?;
            }
            relinks.finish(tx, self.1)
        })
    }

    #[cfg(test)]
    pub fn index_history(
        &self,
        thread: &ThreadSummary,
        mark: &str,
        projection: &Projection,
        usage: &arco_proto::ThreadUsage,
        title: &str,
    ) -> Result<Changes> {
        let usage = (*usage != arco_proto::ThreadUsage::default()).then_some(usage);
        self.change(thread, None, Some((Some(mark), projection, usage)), title)
    }

    pub fn history_usage(&self, id: &str) -> Result<Option<arco_proto::ThreadUsage>> {
        let conn = self.foreground();
        stored_history_usage(&conn, id)
    }

    /// Keeps the packed history of an indexed conversation. An unchanged one is not written.
    #[cfg(feature = "acp")]
    pub fn keep_history(&self, id: &str, data: &[u8]) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO histories SELECT id,?2 FROM threads WHERE id=?1
                 ON CONFLICT(thread) DO UPDATE SET data=excluded.data
                 WHERE data IS NOT excluded.data",
                params![id, data],
            )
            .map_err(internal)?;
        Ok(())
    }

    #[cfg(feature = "acp")]
    pub fn forget_histories(&self, agents: &[String]) -> Result<()> {
        let conn = self.0.lock().unwrap();
        for agent in agents {
            // ';' follows ':', so these are the threads of this agent alone.
            conn.execute(
                "DELETE FROM histories WHERE thread>=?1 AND thread<?2",
                [format!("{agent}:"), format!("{agent};")],
            )
            .map_err(internal)?;
        }
        Ok(())
    }

    #[cfg(feature = "acp")]
    pub fn kept_history(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.foreground()
            .query_row("SELECT data FROM histories WHERE thread=?1", [id], |row| {
                row.get(0)
            })
            .optional()
            .map_err(internal)
    }

    #[cfg(feature = "codex")]
    pub fn remember_history_usage(
        &self,
        id: &str,
        usage: arco_proto::ThreadUsage,
    ) -> Result<arco_proto::ThreadUsage> {
        let conn = self.0.lock().unwrap();
        conn.execute(
            "INSERT OR IGNORE INTO thread_usage SELECT id,?2 FROM threads WHERE id=?1",
            params![id, json(&usage)?],
        )
        .map_err(internal)?;
        Ok(stored_history_usage(&conn, id)?.unwrap_or(usage))
    }

    pub fn attached(&self, thread: &ThreadSummary, title: &str) -> Result<Changes> {
        self.change(thread, None, None, title)
    }

    pub(super) fn change(
        &self,
        thread: &ThreadSummary,
        native: Option<(Option<&str>, &str)>,
        projection: Option<(Option<&str>, &Projection, Option<&arco_proto::ThreadUsage>)>,
        title: &str,
    ) -> Result<Changes> {
        self.batch(|tx| {
            let mut relinks = Relinks::default();
            self.write(tx, thread, native, projection, title, &mut relinks)?;
            relinks.finish(tx, self.1)
        })
    }

    pub(super) fn batch<T>(&self, work: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        arco_agent_api::blocking::check()?;
        let mut conn = self.0.lock().unwrap();
        arco_agent_api::blocking::check()?;
        // A replacement can reuse both the mark and the row IDs of the rolled-back rows.
        cancellable_transaction(&mut conn, work).inspect_err(|_| self.4.clear())
    }

    pub(super) fn write(
        &self,
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
        native: Option<(Option<&str>, &str)>,
        projection: Option<(Option<&str>, &Projection, Option<&arco_proto::ThreadUsage>)>,
        title: &str,
        relinks: &mut Relinks,
    ) -> Result<()> {
        let old = get(tx, &thread.id)?;
        if !relinks.written.contains_key(&thread.id) {
            let link = parent(tx, &thread.id).map_err(internal)?;
            relinks
                .written
                .insert(thread.id.clone(), (old.clone(), link, false));
        }
        relinks.pending.insert(thread.id.clone());
        let chosen = match (&old, native, projection) {
            (Some(old), Some(_), _) if old.live => old,
            (Some(old), None, Some(_)) => old,
            _ => thread,
        };
        let deepseek = Self::choose_archive(old.as_ref(), thread, chosen);
        let chosen = deepseek.as_ref().unwrap_or(chosen);
        // A partial Codex listing can arrive before the state database is
        // readable. Keep the last real title, including in the search index.
        let mut named;
        let codex = crate::history::is_codex(&chosen.agent_id);
        let chosen = if codex
            && chosen.title == "Codex thread"
            && let Some(previous) = old
                .as_ref()
                .filter(|s| !s.title.trim().is_empty() && s.title != "Codex thread")
        {
            named = chosen.clone();
            named.title.clone_from(&previous.title);
            &named
        } else {
            chosen
        };
        let title = if codex && title == "Codex thread" {
            chosen.title.as_str()
        } else {
            title
        };
        // A native history refresh does not know about user-created links or reports.
        let mut delegated;
        let chosen = if let Some(old) = old
            .as_ref()
            .filter(|s| s.parent.as_ref().is_some_and(|p| p.delegated))
            && (native.is_some() || chosen.parent.is_none())
        {
            delegated = chosen.clone();
            delegated.parent.clone_from(&old.parent);
            delegated.preview.clone_from(&old.preview);
            &delegated
        } else {
            chosen
        };
        // Nor how a turn ended that Arco ran.
        let mut told;
        let chosen = if let Some(old) = old.as_ref().filter(|old| old.last_turn.is_some())
            && native.is_some()
        {
            told = chosen.clone();
            told.last_turn.clone_from(&old.last_turn);
            told.unseen_failure_id.clone_from(&old.unseen_failure_id);
            &told
        } else {
            chosen
        };
        if old
            .as_ref()
            .is_none_or(|old| old.created_at != chosen.created_at)
        {
            relinks.pending.extend(dependents(tx, &thread.id)?);
        }
        let internal_flag = chosen.source != ThreadSource::Arco
            && (classified(chosen)
                || (chosen.live && (classified(thread) || old.as_ref().is_some_and(classified))));
        // Only reading the transcript again can clear a refusal. A listing knows too little.
        let refused = !chosen.live
            && match projection {
                Some((Some(_), projection, _)) => projection.refused,
                _ => old.as_ref().is_some_and(|old| {
                    !old.live && old.status == ThreadStatus::Error && !old.failed()
                }),
            };
        save(tx, chosen, internal_flag, refused)?;
        if native.is_none() && projection.is_none() {
            Self::update_attachment(thread, tx)?;
        }
        Self::mark_native(native, tx, thread)?;
        if let Some((mark, projection, usage)) = projection
            && (mark.is_none() || !chosen.live)
        {
            self.save_projection(tx, thread, projection, mark, usage)?;
            reconcile_calls(tx, &thread.id, &projection.calls, relinks)?;
        }
        set_title(tx, &thread.id, title)
    }

    /// Forgets how the last turn ended if the transcript shows that the user has gone on with the
    /// conversation outside of Arco since.
    fn went_on(
        &self,
        tx: &Transaction<'_>,
        id: &str,
        transcript: &Projection,
        title: &str,
        relinks: &mut Relinks,
    ) -> Result<()> {
        if transcript.prompted_at.is_some()
            && let Some(mut thread) = get(tx, id)?.filter(|thread| !thread.live)
            && forget_outdated(&mut thread, transcript.prompted_at)
        {
            self.write(tx, &thread, None, None, title, relinks)?;
        }
        Ok(())
    }

    /// The failures that the user has not seen yet.
    pub fn unseen_failures(&self) -> Result<Vec<String>> {
        let conn = self.foreground();
        let mut stmt = conn
            .prepare_cached("SELECT id FROM threads WHERE summary->>'unseenFailureId' IS NOT NULL")
            .map_err(internal)?;
        collect(&mut stmt, [], |row| row.get(0))
    }

    /// The user has seen this failure. Returns whether it was still news.
    pub fn acknowledge_failure(&self, id: &str, failure: &str) -> Result<bool> {
        let changed = self.0.lock().unwrap().execute(
            "UPDATE threads SET summary=json_set(summary,'$.unseenFailureId',json('null'))
             WHERE id=?1 AND summary->>'unseenFailureId'=?2",
            [id, failure],
        );
        Ok(changed.map_err(internal)? > 0)
    }

    fn update_attachment(thread: &ThreadSummary, tx: &Transaction<'_>) -> Result<()> {
        if thread.live {
            tx.execute(
                "INSERT OR REPLACE INTO attached VALUES (?1,?2)",
                params![thread.id, json(thread)?],
            )
            .map_err(internal)?;
        } else {
            tx.execute("DELETE FROM attached WHERE id=?1", [&thread.id])
                .map_err(internal)?;
        }
        Ok(())
    }

    fn save_projection(
        &self,
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
        projection: &Projection,
        mark: Option<&str>,
        usage: Option<&arco_proto::ThreadUsage>,
    ) -> Result<()> {
        let previous: Option<String> = tx
            .query_row(
                "SELECT indexed FROM threads WHERE id=?1",
                [&thread.id],
                |row| row.get(0),
            )
            .optional()
            .map_err(internal)?
            .flatten();
        tx.execute(
            "UPDATE threads SET prompt=?2, indexed=?3 WHERE id=?1",
            params![thread.id, projection.prompt, mark],
        )
        .map_err(internal)?;
        tx.execute("DELETE FROM rollout_cursors WHERE thread=?1", [&thread.id])
            .map_err(internal)?;
        update_messages(
            tx,
            &thread.id,
            &projection.messages,
            (previous.as_deref(), mark),
            &self.4,
        )?;
        if let Some(usage) = usage {
            tx.execute(
                "INSERT OR REPLACE INTO thread_usage VALUES (?1,?2)",
                params![thread.id, json(usage)?],
            )
            .map_err(internal)?;
        }
        Ok(())
    }

    fn choose_archive(
        old: Option<&ThreadSummary>,
        thread: &ThreadSummary,
        chosen: &ThreadSummary,
    ) -> Option<arco_proto::ThreadSummary> {
        old.filter(|old| thread.agent_id == "deepseek" && old.archived != chosen.archived)
            .map(|old| {
                let mut summary = chosen.clone();
                summary.archived = old.archived;
                summary
            })
    }

    fn mark_native(
        native: Option<(Option<&str>, &str)>,
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
    ) -> Result<()> {
        if let Some((hint, mark)) = native {
            tx.execute(
                "UPDATE threads SET hint=?2, mark=?3 WHERE id=?1",
                params![thread.id, hint, mark],
            )
            .map_err(internal)?;
        }
        Ok(())
    }

    pub fn remove(&self, ids: Vec<String>) -> Result<Changes> {
        let mut conn = self.0.lock().unwrap();
        cancellable_transaction(&mut conn, |tx| {
            let mut changes = Changes::default();
            let mut affected = HashSet::new();
            let mut published = HashSet::new();
            let mut unlink = tx
                .prepare_cached(
                    "DELETE FROM links WHERE child=?1 OR parent=?1
                     RETURNING iif(child=?1,parent,child)",
                )
                .map_err(internal)?;
            for id in ids {
                arco_agent_api::blocking::check()?;
                if get(tx, &id)?.is_some_and(|summary| summary.live) {
                    continue;
                }
                affected.extend(dependents(tx, &id)?);
                // Relinking cannot see the old parent of a child that becomes a root.
                published.extend(collect(&mut unlink, [&id], |row| row.get::<_, String>(0))?);
                delete_thread_messages(tx, &id)?;
                for sql in [
                    "DELETE FROM rollout_cursors WHERE thread=?1",
                    "DELETE FROM threads WHERE id=?1",
                    "DELETE FROM calls WHERE parent=?1",
                    "DELETE FROM call_sessions WHERE parent=?1",
                    "DELETE FROM thread_options WHERE thread=?1",
                    "DELETE FROM thread_usage WHERE thread=?1",
                    "DELETE FROM histories WHERE thread=?1",
                ] {
                    tx.execute(sql, [&id]).map_err(internal)?;
                }
                changes.removed.push(id);
            }
            for id in affected {
                arco_agent_api::blocking::check()?;
                relink(tx, &id, &mut published, self.1).map_err(internal)?;
            }
            for id in published {
                arco_agent_api::blocking::check()?;
                changes.upserted.extend(get(tx, &id)?);
            }
            Ok(changes)
        })
    }

    pub fn created_in_arco(&self) -> Result<Vec<String>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT id FROM threads WHERE source='arco'")
            .map_err(internal)?;
        collect(&mut stmt, [], |row| row.get(0))
    }

    pub fn links(&self) -> Result<Vec<(String, ThreadParent)>> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare_cached("SELECT child, data FROM links ORDER BY child")
            .map_err(internal)?;
        collect(&mut stmt, [], |row| Ok((row.get(0)?, decode(row, 1)?)))
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<()> {
        let mut conn = self.0.lock().unwrap();
        let tx = conn.transaction().map_err(internal)?;
        set_title(&tx, id, title)?;
        tx.commit().map_err(internal)
    }

    pub fn children(&self, id: &str) -> Result<Vec<(String, ThreadParent)>> {
        let conn = self.foreground();
        let mut stmt = conn
            .prepare_cached("SELECT child, data FROM links WHERE parent=?1 ORDER BY child")
            .map_err(internal)?;
        collect(&mut stmt, [id], |row| Ok((row.get(0)?, decode(row, 1)?)))
    }
}
#[cfg(feature = "codex")]
impl Index {
    pub(crate) fn rollout_cursor(&self, id: &str) -> Result<Option<(String, Option<String>)>> {
        use rusqlite::OptionalExtension;
        self.foreground().query_row("SELECT t.indexed,c.cursor FROM threads t LEFT JOIN rollout_cursors c ON c.thread=t.id AND c.mark=t.indexed WHERE t.id=?1 AND t.mark=t.indexed",[id],|r|Ok((r.get(0)?,r.get(1)?))).optional().map_err(internal)
    }

    pub(crate) fn commit_rollout(
        &self,
        expected: &str,
        batch: crate::history::tail::TailBatch,
        title: &str,
        seed: bool,
    ) -> Result<Option<Changes>> {
        self.batch(|tx| {
            let thread = &batch.summary;
            let id = &thread.id;
            let valid = tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND mark=?2 AND (indexed IS ?2) != ?3
                 AND NOT EXISTS(SELECT 1 FROM attached WHERE id=?1))",
                    params![id, expected, seed],
                    |r| r.get::<_, bool>(0),
                )
                .map_err(internal)?;
            if !valid {
                return Ok(None);
            }
            let mut links = Relinks::default();
            let native = Some((batch.hint.as_deref(), batch.mark.as_str()));
            if batch.replace {
                let projection = Some((
                    Some(batch.mark.as_str()),
                    &batch.projection,
                    Some(&batch.usage),
                ));
                self.write(tx, thread, native, projection, title, &mut links)?;
                self.went_on(tx, id, &batch.projection, title, &mut links)?;
            } else {
                self.write(tx, thread, native, None, title, &mut links)?;
                self.went_on(tx, id, &batch.projection, title, &mut links)?;
                let delta = crate::live_index::Delta {
                    partial: true,
                    messages: batch.projection.messages,
                    prompt: batch.projection.prompt.map(Some),
                    ..Default::default()
                };
                if !delta.messages.is_empty() {
                    patch_messages(tx, id, &delta)?;
                }
                tx.execute(
                    "INSERT OR REPLACE INTO thread_usage VALUES (?1,?2)",
                    params![id, json(&batch.usage)?],
                )
                .map_err(internal)?;
                tx.execute(
                    "UPDATE threads SET indexed=?2 WHERE id=?1",
                    params![id, batch.mark],
                )
                .map_err(internal)?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO rollout_cursors VALUES (?1,?2,?3)",
                params![id, batch.mark, batch.cursor],
            )
            .map_err(internal)?;
            Ok(Some(links.finish(tx, self.1)?))
        })
    }
}
