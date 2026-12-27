use super::*;
use arco_relay_client::Target;
use std::sync::Mutex as Store;
use std::time::Duration;
use uuid::Uuid;
use vault::{Attempt, Card};

#[derive(Default)]
pub(crate) struct Memory(Store<HashMap<String, Vec<u8>>>, AtomicBool);
impl Vault for Memory {
    fn ids(&self) -> Option<Vec<String>> {
        Some(self.0.lock().unwrap().keys().cloned().collect())
    }
    fn load(&self, id: String) -> Option<Vec<u8>> {
        self.0.lock().unwrap().get(&id).cloned()
    }
    fn store(&self, id: String, data: Vec<u8>) -> bool {
        if self.1.load(Ordering::Relaxed) {
            return false;
        }
        self.0.lock().unwrap().insert(id, data);
        true
    }
    fn remove(&self, id: String) -> bool {
        self.0.lock().unwrap().remove(&id).is_some()
    }
}

/// The key store of the phone, which every controller of the app reads.
pub(crate) struct Shared(pub(crate) Arc<Memory>);
impl Vault for Shared {
    fn ids(&self) -> Option<Vec<String>> {
        self.0.ids()
    }
    fn load(&self, id: String) -> Option<Vec<u8>> {
        self.0.load(id)
    }
    fn store(&self, id: String, data: Vec<u8>) -> bool {
        self.0.store(id, data)
    }
    fn remove(&self, id: String) -> bool {
        self.0.remove(id)
    }
}

pub(crate) fn card() -> Card {
    serde_json::from_value(serde_json::json!({
        "schema":1,"id":Uuid::new_v4().to_string(),"name":"sample",
        "target":Target{origin:"https://example.org".into(),host_key:"test".into(),route:"test".into()},
"key":vec![0u8;32],"device":"dev","seen":0,"journal":[]
    })).unwrap()
}

fn send() -> Attempt {
    Attempt {
        project: String::new(),
        id: "test".into(),
        method: "threads.send".into(),
        params: serde_json::json!({"threadId":"t1"}),
        confirmed: false,
    }
}

#[tokio::test]
async fn asking_for_the_next_batch_acknowledges_the_last_one() {
    let c = Controller::new(Box::<Memory>::default());
    c.next_batch().await.unwrap();
    // The app can still go to the background before it has applied this one.
    assert_eq!(*c.taken.borrow(), 0);
    assert!(c.try_batch().is_none());
    assert_eq!(*c.taken.borrow(), 1);
}

#[test]
fn failed_writes_roll_back_and_another_locked_card_does_not_block_send() {
    let vault = Memory::default();
    vault.store(Uuid::new_v4().to_string(), vec![0]);
    let mut c = card();
    assert_eq!(c.stage(&vault, send(), (32, 0)), Err(Failure::Busy));
    assert_eq!(
        c.stage(&vault, send(), (1, 8 * 1024 * 1024)),
        Err(Failure::Busy)
    );
    vault.1.store(true, Ordering::Relaxed);
    assert_eq!(c.stage(&vault, send(), (0, 0)), Err(Failure::Locked));
    assert!(c.journal.is_empty());
    vault.1.store(false, Ordering::Relaxed);
    c.stage(&vault, send(), (0, 0)).unwrap();
    vault.1.store(true, Ordering::Relaxed);
    assert_eq!(c.clear(&vault, "test"), Err(Failure::Locked));
    assert_eq!(c.journal.len(), 1);
    assert_eq!(Card::load(&vault, &c.id).unwrap().journal.len(), 1);
}

#[tokio::test]
async fn close_releases_reader_and_no_commands_cross_generations() {
    let c = Controller::new(Box::<Memory>::default());
    let first = c.next_batch().await.unwrap();
    assert!(c.submit(first.generation, Operation::Hosts));
    assert!(!c.submit(first.generation, Operation::Hosts));
    let next = c.next_batch().await.unwrap();
    assert_ne!(next.generation, first.generation);
    assert!(c.submit(
        first.generation,
        Operation::Send {
            text: "never".into(),
            steer: false
        }
    ));
    assert_eq!(
        c.next_batch().await.unwrap().snapshot.unwrap().failure,
        Some(Failure::StaleView)
    );
    c.disconnect();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), c.next_batch())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn paired_connections_read_cards_and_refuse_pending_ones_before_dialing() {
    let vault = Memory::default();
    let missing = Uuid::new_v4().to_string();
    assert!(matches!(
        connect_paired(&vault, &missing).await,
        Err(Failure::Locked)
    ));
    let mut pending = card();
    pending.device = None;
    pending.save(&vault).unwrap();
    let stored = vault.load(pending.id.clone()).unwrap();
    // A pending card has no confirmed device. Refuse it without opening a socket and without
    // rewriting the card that its controller still owns.
    vault.1.store(true, Ordering::Relaxed);
    assert!(matches!(
        connect_paired(&vault, &pending.id).await,
        Err(Failure::Locked)
    ));
    assert_eq!(vault.load(pending.id.clone()).unwrap(), stored);
}
