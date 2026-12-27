#![forbid(unsafe_code)]

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();

mod session;
mod vault;
mod view;
pub use arco_relay_client::{Connection, packet};
pub use vault::Vault;
pub use view::{Approval, ConfirmedDraft, Entry, Prompt, View};

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock},
};
use tokio::{
    runtime::Runtime,
    sync::{Mutex, mpsc, watch},
    task::JoinHandle,
};

type Result<T> = std::result::Result<T, Failure>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Failure {
    InvalidOffer,
    HostUnavailable,
    UntrustedKey,
    Locked,
    Busy,
    PermissionDenied,
    StaleView,
    DeliveryUnknown,
    UnsupportedVersion,
    TransportClosed,
    TooLarge,
    RevokeUnconfirmed,
    DuplicateHost,
}

#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
pub enum Operation {
    Hosts,
    Inspect {
        offer: String,
    },
    Pair,
    Select {
        id: String,
    },
    Resume {
        id: String,
        project: String,
        thread: String,
    },
    Rename {
        id: String,
        name: String,
    },
    Forget {
        id: String,
    },
    Projects,
    Project {
        path: String,
    },
    MoreThreads,
    Open {
        id: String,
    },
    Earlier,
    Start {
        agent: String,
        text: String,
    },
    Send {
        text: String,
        steer: bool,
    },
    Recover {
        id: String,
    },
    Discard {
        id: String,
    },
    Respond {
        action: String,
        option: Option<String>,
        answers: HashMap<String, Vec<String>>,
    },
    DismissReply {
        action: String,
    },
    Interrupt {
        turn: String,
    },
    /// Takes back a message that waits in the queue.
    CancelQueued {
        id: String,
    },
    Preview {
        path: String,
        diff: bool,
    },
    HidePreview,
    Revoke,
}

/// A snapshot replaces all prior state. Otherwise append only contiguous deltas
/// to the indicated item. Generation changes always start with a snapshot.
/// `first_seq` directly follows the last batch. The numbers of events that change
/// nothing on screen belong to the next batch, so a range can be longer than its text.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
pub struct Batch {
    pub generation: u64,
    pub first_seq: u64,
    pub last_seq: u64,
    pub snapshot: Option<View>,
    pub item: String,
    pub delta: String,
    pub completed: bool,
}

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .thread_name("arco-controller")
        .build()
        .expect("controller runtime")
});

/// One foreground owner. Dropping it cancels connect, pairing and RPC reads.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct Controller {
    busy: AtomicBool,
    worker: JoinHandle<()>,
    commands: mpsc::Sender<(u64, Operation)>,
    updates: Mutex<mpsc::Receiver<Batch>>,
    /// How many batches the client has received.
    received: AtomicU64,
    /// How many of them it is done with. The worker learns from this that a draft was cleared.
    taken: watch::Sender<u64>,
}

#[cfg_attr(feature = "ffi", uniffi::export)]
impl Controller {
    #[cfg_attr(feature = "ffi", uniffi::constructor)]
    pub fn new(vault: Box<dyn Vault>) -> Arc<Self> {
        // Only one outstanding UI action. No second click can silently become
        // another submission while the first one awaits its acknowledgement.
        let (commands, rx) = mpsc::channel(1);
        let (tx, updates) = mpsc::channel(1);
        let (taken, done) = watch::channel(0);
        let worker = RUNTIME.spawn(session::run(vault, rx, tx, done));
        Arc::new(Self {
            busy: AtomicBool::new(false),
            worker,
            commands,
            updates: Mutex::new(updates),
            received: AtomicU64::new(0),
            taken,
        })
    }
    pub fn submit(&self, generation: u64, operation: Operation) -> bool {
        if self.busy.swap(true, Ordering::AcqRel) {
            return false;
        }
        if self.commands.try_send((generation, operation)).is_err() {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        true
    }
    /// Ask again only once the last batch is applied, because this also acknowledges it.
    pub async fn next_batch(&self) -> Option<Batch> {
        self.acknowledge();
        self.receive(self.updates.lock().await.recv().await)
    }
    pub fn disconnect(&self) {
        self.worker.abort()
    }
    pub fn revision(&self) -> u32 {
        4
    }
}

impl Controller {
    fn acknowledge(&self) {
        let received = self.received.load(Ordering::Acquire);
        self.taken
            .send_if_modified(|taken| std::mem::replace(taken, received) != received);
    }
    fn receive(&self, batch: Option<Batch>) -> Option<Batch> {
        if batch.is_some() {
            self.received.fetch_add(1, Ordering::AcqRel);
        }
        if batch.as_ref().is_some_and(|b| b.completed) {
            self.busy.store(false, Ordering::Release)
        }
        batch
    }
    pub fn try_batch(&self) -> Option<Batch> {
        self.acknowledge();
        self.receive(self.updates.try_lock().ok()?.try_recv().ok())
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        self.disconnect()
    }
}

/// A verified relay circuit to a paired host for a client that speaks Arco RPC itself, such as
/// the Windows window that shows the host with its full native interface.
pub struct Paired {
    /// The local label of the card.
    pub name: String,
    pub connection: Connection,
}

/// Connects with a paired card without starting a [`Controller`]. The card is only read, so the
/// controller that paired it stays its single writer. A pending card has no confirmed device and
/// cannot connect until its pairing finishes.
pub async fn connect_paired(vault: &dyn Vault, id: &str) -> std::result::Result<Paired, Failure> {
    let card = vault::Card::load(vault, id)?;
    let device = card.device.as_deref().ok_or(Failure::Locked)?;
    let connection = arco_relay_client::connect(&card.target, &card.key, Some(device))
        .await
        .map_err(|error| {
            if error.is::<arco_relay_client::Untrusted>() {
                Failure::UntrustedKey
            } else {
                Failure::HostUnavailable
            }
        })?;
    Ok(Paired {
        name: card.name.clone(),
        connection,
    })
}

#[cfg(test)]
mod tests;
