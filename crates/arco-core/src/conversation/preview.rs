use super::{
    AgentError, Arc, Core, ErrorCode, Intent, Preview, Reservation, Result, TransactionBehavior,
    body_bytes, busy, check_reservation_clear, digest, internal, params, retry_record, route,
    stage_body,
};

impl Core {
    pub(super) async fn wait_for_turn(
        self: &Arc<Self>,
        owner: &crate::sessions::Thread,
        stop: &mut tokio::sync::watch::Receiver<u64>,
        p: &Intent,
    ) -> Result<()> {
        if owner.claim_route() {
            return Ok(());
        }
        self.reserve_turn(p).await?;
        let result = self.await_route_claim(owner, stop).await;
        let id = p.thread_id.clone();
        if let Err(error) = self
            .ledger(move |db| {
                retry_record(db, |db| {
                    db.execute(
                        "DELETE FROM reservation WHERE thread=? AND reason='waiting'",
                        [&id],
                    )
                    .map_err(internal)?;
                    Ok(())
                })
            })
            .await
        {
            self.ledger_store
                .interrupted
                .lock()
                .unwrap()
                .insert(p.thread_id.clone());
            return Err(error);
        }
        result
    }

    async fn reserve_turn(self: &Arc<Self>, p: &Intent) -> Result<()> {
        let id = p.thread_id.clone();
        let key = if p.client_message_id.is_empty() {
            digest((&id, crate::now()))?
        } else {
            p.client_message_id.clone()
        };
        let copy = p.content.clone();
        let body = tokio::task::spawn_blocking(move || body_bytes(&copy))
            .await
            .map_err(internal)??;
        self.ledger(move |db| {
            let tx = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(internal)?;
            check_reservation_clear(&tx, &id)?;
            let root = route(&tx, &id, "").map_err(internal)?.root;
            let body = stage_body(&tx, format!("r:{id}"), &root, body)?;
            tx.execute(
                "INSERT INTO reservation(thread, receipt, body, reason) VALUES(?, ?, ?,
                    'waiting')",
                params![id, key, body],
            )
            .map_err(|_| {
                AgentError::new(ErrorCode::Busy, "Recover the earlier reservation first")
            })?;
            tx.commit().map_err(internal)
        })
        .await?;
        #[cfg(test)]
        self.ledger_store.reserved.notify_one();
        Ok(())
    }

    async fn await_route_claim(
        &self,
        owner: &crate::sessions::Thread,
        stop: &mut tokio::sync::watch::Receiver<u64>,
    ) -> Result<()> {
        use std::sync::atomic::Ordering;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(23 * 3600);
        let signal = owner.route_waiter();
        // Earlier queued prompts keep their native recipient. Approval replies and
        // interrupts remain available while this reservation owns the next send.
        loop {
            if owner.claim_route() {
                break;
            }
            if owner.queue_blocked() && owner.reservation.load(Ordering::Acquire) != 2 {
                return Err(AgentError::new(ErrorCode::Busy, owner.how_to_unblock()));
            }
            if self.is_shutting_down() {
                return Err(busy());
            }
            tokio::select! {
                _=tokio::time::sleep_until(deadline)=>return Err(busy()),
                _=stop.changed()=>return Err(AgentError::new(
                    ErrorCode::Busy,"Takeover cancelled")),
                _=signal.notified()=>{},
                _guard=owner.operations.lock(), if owner.reservation.load(Ordering::Acquire)==1 && owner.route_ready()=>{
                    if owner.claim_route_locked(){break;}
                }
            }
        }

        Ok(())
    }

    pub(crate) async fn preview(self: &Arc<Self>, p: Intent) -> Result<Preview> {
        let _lifecycle = self.ledger_store.lifecycle.try_read().map_err(|_| busy())?;
        let owner = self.preview_owner(&p.thread_id).await?;
        let _gate = free_route(&owner).await?;
        let mut stop = owner.cancel_route.subscribe();
        owner
            .reservation
            .store(1, std::sync::atomic::Ordering::Release);
        let _reservation = Reservation(&owner.reservation);
        // The history goes along as it is once the source has finished.
        self.wait_for_turn(&owner, &mut stop, &p).await?;
        let (p, content_key) = tokio::task::spawn_blocking(move || {
            let key = digest(&p.content)?;
            Ok::<_, AgentError>((p, key))
        })
        .await
        .map_err(internal)??;
        let preview = self.prepare_route(&p, &content_key).await?.2;
        if stop.has_changed().unwrap_or(true) {
            return Err(AgentError::new(ErrorCode::Busy, "Takeover cancelled"));
        }
        Ok(preview)
    }
}

/// Something else can be on its way through a conversation for a moment, such as a message of Arco.
/// That is no reason to turn the user away.
pub(super) async fn free_route(
    thread: &crate::sessions::Thread,
) -> Result<tokio::sync::RwLockWriteGuard<'_, ()>> {
    let free = tokio::time::timeout(std::time::Duration::from_secs(5), thread.route_gate.write());
    free.await.map_err(|_| busy())
}
#[cfg(test)]
mod wake_tests {
    use super::*;
    use std::{sync::atomic::Ordering, time::Duration};
    #[tokio::test]
    async fn route_claim_waits_for_the_operation_and_wakes_on_shutdown() {
        let folder = tempfile::tempdir().unwrap();
        let home =
            crate::home::Home::open(folder.path().join(".arco"), folder.path().into()).unwrap();
        let registry =
            crate::registry::Registry::new(Vec::<Arc<dyn arco_agent_api::Agent>>::new()).unwrap();
        let core = Core::new(home, registry);
        core.sessions
            .insert_test_status(&core, "idle", arco_proto::ThreadStatus::Idle);
        let owner = core.sessions.get("codex:idle").unwrap();
        owner.reservation.store(1, Ordering::Release);
        let operation = owner.operations.lock().await;
        let mut stop = owner.cancel_route.subscribe();
        let wait = core.await_route_claim(&owner, &mut stop);
        tokio::pin!(wait);
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut wait)
                .await
                .is_err()
        );
        drop(operation);
        tokio::time::timeout(Duration::from_secs(2), wait)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(owner.reservation.load(Ordering::Acquire), 3);

        core.sessions
            .insert_test_status(&core, "busy", arco_proto::ThreadStatus::Running);
        let busy = core.sessions.get("codex:busy").unwrap();
        busy.reservation.store(1, Ordering::Release);
        let mut stop = busy.cancel_route.subscribe();
        let wait = core.await_route_claim(&busy, &mut stop);
        tokio::pin!(wait);
        assert!(
            tokio::time::timeout(Duration::from_millis(5), &mut wait)
                .await
                .is_err()
        );
        core.shutdown().await;
        assert!(
            tokio::time::timeout(Duration::from_secs(2), wait)
                .await
                .unwrap()
                .is_err()
        );
    }
}
