use super::{
    Changes, HashSet, Index, IndexedHistory, Mark, NativeMark, OptionalExtension, Projection,
    Relinks, Result, ThreadParent, ThreadSource, ThreadStatus, ThreadSummary, Transaction,
    call_rows, cancellable_transaction, classified, collect, decode, delete_thread_messages,
    dependents, get, internal, json, params, parent, patch_calls, patch_messages, relink, save,
    set_title, stored_call_rows, stored_history_usage, update_messages,
};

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
        cancellable_transaction(&mut conn, work)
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
        let new_calls = projection
            .filter(|(mark, _, _)| mark.is_none() || !chosen.live)
            .map(|(_, projection, _)| Self::changed_calls(&projection.calls, tx, thread))
            .transpose()?
            .flatten();
        let calls_changed = new_calls.is_some();
        if calls_changed
            || old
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
                _ => old
                    .as_ref()
                    .is_some_and(|old| !old.live && old.status == ThreadStatus::Error),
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
            if let Some(rows) = new_calls.as_ref() {
                Self::save_calls(tx, thread, rows)?;
                relinks.pending.extend(dependents(tx, &thread.id)?);
            }
        }
        if calls_changed {
            relinks.written.get_mut(&thread.id).unwrap().2 = true;
        }
        set_title(tx, &thread.id, title)
    }

    fn save_calls(
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
        rows: &crate::storage::relationships::CallRows,
    ) -> Result<()> {
        tx.execute("DELETE FROM calls WHERE parent=?1", [&thread.id])
            .map_err(internal)?;
        tx.execute("DELETE FROM call_sessions WHERE parent=?1", [&thread.id])
            .map_err(internal)?;
        for (key, target, evidence) in &rows.calls {
            arco_agent_api::blocking::check()?;
            tx.execute(
                "INSERT INTO calls VALUES (?1,?2,?3,?4)",
                params![thread.id, key, target, evidence],
            )
            .map_err(internal)?;
        }
        for (child, key) in &rows.sessions {
            arco_agent_api::blocking::check()?;
            tx.execute(
                "INSERT OR IGNORE INTO call_sessions VALUES (?1,?2,?3)",
                params![child, thread.id, key],
            )
            .map_err(internal)?;
        }
        Ok(())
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

    fn changed_calls(
        calls: &[crate::links::Call],
        tx: &Transaction<'_>,
        thread: &ThreadSummary,
    ) -> Result<Option<crate::storage::relationships::CallRows>> {
        // Re-projecting an unchanged transcript leaves every link as it was; skipping the relink
        // keeps bulk reindexing from rescanning all possible children of each parent. A workspace
        // file a call fed to a child is read again when that child relinks itself; rereading it
        // for every parent reindex made the rebuild as slow as before.
        let old = stored_call_rows(tx, &thread.id)?;
        let new = call_rows(calls, &old.calls)?;
        Ok((old != new).then_some(new))
    }

    pub fn remove(&self, ids: Vec<String>) -> Result<Changes> {
        let mut conn = self.0.lock().unwrap();
        cancellable_transaction(&mut conn, |tx| {
            let mut changes = Changes::default();
            let mut affected = HashSet::new();
            let mut published = HashSet::new();
            for id in ids {
                arco_agent_api::blocking::check()?;
                if get(tx, &id)?.is_some_and(|summary| summary.live) {
                    continue;
                }
                affected.extend(dependents(tx, &id)?);
                published.extend(
                    parent(tx, &id)
                        .map_err(internal)?
                        .map(|value| value.thread_id),
                );
                delete_thread_messages(tx, &id)?;
                for sql in [
                    "DELETE FROM rollout_cursors WHERE thread=?1",
                    "DELETE FROM threads WHERE id=?1",
                    "DELETE FROM calls WHERE parent=?1",
                    "DELETE FROM call_sessions WHERE parent=?1",
                    "DELETE FROM links WHERE child=?1 OR parent=?1",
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
            } else {
                self.write(tx, thread, native, None, title, &mut links)?;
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
