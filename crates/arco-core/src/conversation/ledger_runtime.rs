use super::{
    Arc, Connection, Core, Health, Ledger, LedgerOpening, OptionalExtension, Result, busy,
    internal, params, reap_blobs, reclaim_pages, repair_pending, store_id,
};

impl Core {
    pub(crate) fn start_ledger(self: &Arc<Self>) {
        if *self.ledger_store.ready.borrow() {
            return;
        }
        let core = self.clone();
        let start = std::thread::Builder::new()
            .name("arco-ledger-open".into())
            .spawn(move || {
                let store = &core.ledger_store;
                let _opening = LedgerOpening(store);
                // The durable index covers a crash between the binding commit and its
                // state.json backup. Publish it before any size-dependent recovery work.
                if let Ok(db) = Connection::open_with_flags(
                    &store.path,
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
                ) {
                    let ids = db
                        .prepare("SELECT thread FROM member")
                        .and_then(|mut query| {
                            query
                                .query_map([], |row| row.get::<_, String>(0))?
                                .collect::<rusqlite::Result<Vec<_>>>()
                        });
                    if let Ok(ids) = ids {
                        store.members.write().unwrap().extend(ids);
                        store.indexed.send_replace(true);
                    }
                }
                let loaded = Ledger::open(&core.home);
                if let Some(db) = loaded.connection.lock().unwrap().as_ref() {
                    core.reconcile_candidates(db);
                }
                *store.members.write().unwrap() = loaded.members.into_inner().unwrap();
                *store.connection.lock().unwrap() = loaded.connection.lock().unwrap().take();
                store.damaged.store(
                    loaded.damaged.into_inner(),
                    std::sync::atomic::Ordering::Release,
                );
                store.indexed.send_replace(true);
                store.ready.send_replace(true);
            });
        if start.is_err() {
            self.ledger_store.indexed.send_replace(true);
            self.ledger_store.ready.send_replace(true);
        }
    }
    pub(crate) async fn membership_ready(&self, id: &str) -> bool {
        let ledger = &self.ledger_store;
        if !*ledger.ready.borrow() {
            if !self.managed_thread(id) && !*ledger.indexed.borrow() {
                let mut index = ledger.indexed.subscribe();
                let _ = index.wait_for(|known| *known).await;
            }
            if self.managed_thread(id) {
                self.ledger_ready().await;
            }
        }
        self.managed_thread(id)
    }

    pub(crate) async fn finish_ledger(&self) {
        let store = &self.ledger_store;
        if !*store.ready.borrow() || store.damaged.load(std::sync::atomic::Ordering::Acquire) {
            return;
        }
        let Ok(idle) = store.slots.clone().try_acquire_owned() else {
            return;
        };
        let connection = store.connection.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _idle = idle;
            // If work is still in flight leave the marker dirty for the next open.
            let Ok(connection) = connection.try_lock() else {
                return;
            };
            if let Some(db) = connection.as_ref()
                && reclaim_pages(db).is_ok()
            {
                let _ = db.execute_batch(
                    "UPDATE ledger_lifecycle SET clean=1 WHERE singleton=1;
                         PRAGMA wal_checkpoint(PASSIVE);",
                );
            }
        })
        .await;
    }

    pub(crate) async fn ledger_ready(&self) {
        if !*self.ledger_store.ready.borrow() {
            let mut rx = self.ledger_store.ready.subscribe();
            let _ = rx.wait_for(|v| *v).await;
        }
    }
    pub(crate) fn conversation_health(&self) -> Health {
        let store = &self.ledger_store;
        let affected = store.members.read().unwrap().len();
        let damaged = store.damaged.load(std::sync::atomic::Ordering::Acquire)
            || (affected > 0 && !store.path.is_file());
        let challenge = if damaged {
            let value = format!("{}-{}", crate::now(), affected);
            *store.challenge.lock().unwrap() = Some((value.clone(), std::time::Instant::now()));
            Some(value)
        } else {
            None
        };
        Health {
            status: if damaged { "recovery" } else { "ready" }.into(),
            affected,
            challenge,
        }
    }

    pub(crate) async fn recover_ledger(self: &Arc<Self>, challenge: String) -> Result<()> {
        self.ledger_ready().await;
        let core = self.clone();
        let exclusive = self
            .ledger_store
            .lifecycle
            .clone()
            .try_write_owned()
            .map_err(|_| busy())?;
        let permit = self
            .ledger_store
            .slots
            .clone()
            .try_acquire_many_owned(1)
            .map_err(|_| busy())?;
        tokio::task::spawn_blocking(move || {
            let _exclusive = exclusive;
            let _permit = permit;
            let store = &core.ledger_store;
            let valid = store
                .challenge
                .lock()
                .unwrap()
                .take()
                .is_some_and(|(key, at)| key == challenge && at.elapsed().as_secs() < 60);
            if !valid
                || core.sessions.has_active_work()
                || core.sessions.routing_busy()
                || core
                    .home
                    .read_state(|s| !s.provisional.is_empty() || !s.pending_bindings.is_empty())
            {
                return Err(busy());
            }
            Self::recover_store(store, &core)?;
            store
                .damaged
                .store(false, std::sync::atomic::Ordering::Release);
            Ok(())
        })
        .await
        .map_err(internal)?
    }

    fn recover_store(
        store: &crate::conversation::Ledger,
        core: &Arc<crate::service::Core>,
    ) -> Result<()> {
        let mut connection = store.connection.lock().unwrap();
        store
            .damaged
            .store(true, std::sync::atomic::Ordering::Release);
        *connection = None;
        let archive = core
            .home
            .root()
            .join(format!("conversation-recovery-{}", crate::now()));
        std::fs::create_dir(&archive).map_err(internal)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let name = format!("conversations.sqlite3{suffix}");
            let source = core.home.root().join(&name);
            if source.try_exists().map_err(internal)? {
                std::fs::rename(source, archive.join(name)).map_err(internal)?;
            }
        }
        let bodies = store.path.with_extension("custody");
        if bodies.try_exists().map_err(internal)? {
            std::fs::rename(&bodies, archive.join("conversations.custody")).map_err(internal)?;
        }
        *store.preview.lock().unwrap() = None;
        let db = Ledger::connect(&store.path, true).map_err(internal)?;
        let identity = store_id(&db).map_err(internal)?;
        core.home.change_state(|s| {
            s.managed_threads.clear();
            s.pending_bindings.clear();
            s.conversation_store = Some(identity);
        })?;
        store.unsettled.lock().unwrap().clear();
        store.interrupted.lock().unwrap().clear();
        store.members.write().unwrap().clear();
        for thread in core.sessions.snapshot() {
            thread.reset_management();
        }
        *connection = Some(db);
        Ok(())
    }

    /// A hint for the local desktop on activation. The RPC rechecks membership.
    pub fn may_be_managed(&self, id: &str) -> bool {
        !*self.ledger_store.indexed.borrow()
            || self
                .ledger_store
                .members
                .try_read()
                .map_or(true, |ids| ids.contains(id))
    }

    pub(crate) async fn active_member(self: &Arc<Self>, thread: String) -> Result<Option<String>> {
        self.check_thread_visible(&thread)?;
        if !self.membership_ready(&thread).await {
            return Ok(None);
        }
        let active = self
            .ledger(move |db| {
                db.query_row(
                    "SELECT active FROM route JOIN member USING(root) WHERE thread=?",
                    [thread],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(internal)
            })
            .await?;
        Ok(active.filter(|id| !self.thread_deleted(id)))
    }

    pub(crate) fn managed_thread(&self, id: &str) -> bool {
        self.ledger_store.members.read().unwrap().contains(id)
    }

    pub(super) async fn remember_member(self: &Arc<Self>, id: String) -> Result<()> {
        if !self
            .ledger_store
            .members
            .write()
            .unwrap()
            .insert(id.clone())
        {
            return Ok(());
        }
        let core = self.clone();
        tokio::task::spawn_blocking(move || {
            core.home.change_state(|s| {
                s.managed_threads.insert(id);
            })
        })
        .await
        .map_err(internal)?
    }

    pub(super) async fn ledger<T: Send + 'static>(
        self: &Arc<Self>,
        action: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.ledger_task((), action)
            .await?
            .await
            .map_err(internal)?
    }

    /// Queue on a fair one-permit writer before releasing any ordering guard.
    /// No blocking worker is allocated until its turn. Stop can pass during fsync.
    pub(super) async fn ledger_task<T: Send + 'static, G: Send>(
        self: &Arc<Self>,
        ordered: G,
        action: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<tokio::task::JoinHandle<Result<T>>> {
        self.ledger_ready().await;
        let core = self.clone();
        let slot = self
            .ledger_store
            .slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| busy())?;
        drop(ordered);
        Ok(tokio::task::spawn_blocking(move || {
            let _slot = slot;
            let store = &core.ledger_store;
            let mut guard = store.connection.lock().unwrap();
            if store.damaged.load(std::sync::atomic::Ordering::Acquire)
                || (guard.is_some() && !store.path.is_file())
            {
                return Err(internal("Conversation store requires recovery"));
            }
            if guard.is_none() {
                let db = Ledger::connect(&store.path, true).map_err(|e| {
                    store
                        .damaged
                        .store(true, std::sync::atomic::Ordering::Release);
                    internal(e)
                })?;
                let identity = store_id(&db).map_err(internal)?;
                core.home
                    .change_state(|s| s.conversation_store = Some(identity))?;
                *guard = Some(db);
            }
            let db = guard.as_mut().unwrap();
            repair_pending(&core.home, db);
            Self::repair_interrupted(store, db)?;
            if core.is_shutting_down() {
                db.execute(
                    "UPDATE ledger_lifecycle SET clean=0 WHERE singleton=1 AND clean=1",
                    [],
                )
                .map_err(internal)?;
            }
            let before = db.total_changes();
            let result = action(db);
            if db.total_changes() != before {
                core.reconcile_candidates(db);
                let _ = reap_blobs(db, false);
            }
            result
        }))
    }

    fn repair_interrupted(store: &Ledger, db: &Connection) -> Result<()> {
        // Repair only writes this process knows failed. An unrelated
        // in-flight submission must never become eligible for manual retry.
        {
            let mut pending = store.unsettled.lock().unwrap();
            for (&seq, &phase) in pending.iter() {
                db.execute("UPDATE operation SET phase=?1,estimate=CASE WHEN ?1='rejected' THEN 0 ELSE estimate END,
                        reserved=CASE WHEN ?1='rejected' THEN 0 ELSE reserved END WHERE seq=?2 AND phase='dispatching'",
                        params![phase,seq]).map_err(internal)?;
            }
            pending.clear();
            let mut interrupted = store.interrupted.lock().unwrap();
            for id in interrupted.iter() {
                db.execute(
                    "UPDATE reservation SET reason='recovery' WHERE thread=? AND reason='waiting'",
                    [id],
                )
                .map_err(internal)?;
            }
            interrupted.clear();
        }
        Ok(())
    }
}
