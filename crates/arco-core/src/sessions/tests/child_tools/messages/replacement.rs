use super::*;
use tokio::sync::Semaphore;

#[tokio::test]
async fn a_replacement_withdraws_only_the_refused_message_of_the_old_turn() {
    for (busy_first, stop_fails) in [(true, false), (false, false), (true, true)] {
        let pair = Pair::new().await;
        let world = &pair.setup.world;
        until(|| pair.child.state.lock().unwrap().active()).await;
        let receipt = Arc::new(Semaphore::new(0));
        let stop = Arc::new(Semaphore::new(0));
        *world.receipts.lock().unwrap() = Some(receipt.clone());
        *world.stop_receipt.lock().unwrap() = Some(stop.clone());
        *world.fails_to_stop.lock().unwrap() = stop_fails;
        *world.slow_to_stop.lock().unwrap() = true;
        world.refusals.lock().unwrap().push_back(ErrorCode::Busy);
        let old = pair.call(
            "arco_message_child",
            json!({"id":pair.id(), "text":"Old", "wait":false}),
        );
        let replace = async {
            until(|| Arc::strong_count(&receipt) == 3).await;
            *world.receipts.lock().unwrap() = None;
            let replacement = pair.call(
                "arco_message_child",
                json!({"id":pair.id(), "text":"Instead", "interrupt":true}),
            );
            let release = async {
                until(|| world.stop_receipt.lock().unwrap().is_none()).await;
                if busy_first {
                    receipt.add_permits(1);
                    until(|| world.refusals.lock().unwrap().is_empty()).await;
                }
                stop.add_permits(1);
                if !busy_first {
                    until(|| !world.stopped.lock().unwrap().is_empty()).await;
                    receipt.add_permits(1);
                }
                pair.ends("s2", "c1", ThreadStatus::Idle);
            };
            let ((message, failed), ()) = tokio::join!(replacement, release);
            assert_eq!(failed, stop_fails, "{message}");
        };
        tokio::join!(old, replace);
        let expected = if stop_fails { "Old" } else { "Instead" };
        until(|| !pair.sent("s2").is_empty()).await;
        assert_eq!(pair.sent("s2"), [expected]);
        assert!(pair.steered("s2").is_empty());
        assert!(!pair.child.state.lock().unwrap().inbox.has_words());
    }
}

#[tokio::test]
async fn a_refused_replacement_cannot_restore_a_previous_turn_guard() {
    let pair = Pair::new().await;
    let world = &pair.setup.world;
    until(|| pair.child.state.lock().unwrap().active()).await;
    let before = pair.child.relay_actions().unwrap();
    let stale = arco_proto::rpc::RelayInterruptParams {
        thread_id: pair.id(),
        incarnation: before.incarnation.unwrap(),
        turn_id: before.turn_id.unwrap(),
    };
    let stop = Arc::new(Semaphore::new(0));
    *world.stop_receipt.lock().unwrap() = Some(stop.clone());
    *world.fails_to_stop.lock().unwrap() = true;
    let replace = pair.call(
        "arco_message_child",
        json!({"id":pair.id(), "text":"Instead", "interrupt":true}),
    );
    let advance = async {
        until(|| world.stop_receipt.lock().unwrap().is_none()).await;
        pair.ends("s2", "c1", ThreadStatus::Idle);
        pair.works("s2", "autonomous");
        until(|| pair.child.relay_actions().unwrap().turn_id.is_some()).await;
        let next = pair.child.relay_actions().unwrap().turn_id.unwrap();
        stop.add_permits(1);
        next
    };
    let ((message, failed), next) = tokio::join!(replace, advance);
    assert!(failed, "{message}");
    assert_ne!(next, stale.turn_id);
    assert_eq!(pair.child.relay_actions().unwrap().turn_id, Some(next));
    *world.fails_to_stop.lock().unwrap() = false;
    let rejected = pair.child.interrupt_relay(stale).await.unwrap_err();
    assert_eq!(rejected.message, "Stale turn");
    assert!(world.stopped.lock().unwrap().is_empty());
}
