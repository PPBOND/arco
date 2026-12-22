use super::*;
use std::time::Duration;

/// The host's end of one circuit.
struct Peer {
    requests: queue::UnboundedReceiver<Message>,
    replies: queue::UnboundedSender<Message>,
}

impl Peer {
    fn pair() -> (Self, Socket) {
        let (outgoing, requests) = queue::unbounded_channel();
        let (replies, incoming) = queue::unbounded_channel();
        (
            Self { requests, replies },
            Socket::Channel { incoming, outgoing },
        )
    }

    async fn request(&mut self) -> Value {
        let message = tokio::time::timeout(Duration::from_secs(5), self.requests.recv())
            .await
            .expect("a request reaches this circuit")
            .expect("the circuit is open");
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    fn reply(&self, request: &Value, result: Value) {
        let text = json!({"id":request["id"],"result":result}).to_string();
        self.replies.send(Message::Text(text.into())).unwrap();
    }

    async fn closed(&mut self) {
        let end = tokio::time::timeout(Duration::from_secs(5), self.requests.recv());
        assert!(end.await.expect("the circuit closes").is_none());
    }
}

struct Computer {
    commands: queue::UnboundedSender<Command>,
    main: Peer,
    /// Each second circuit once it is open.
    circuits: queue::UnboundedReceiver<Peer>,
    /// Second circuits open while this has permits.
    gate: Arc<tokio::sync::Semaphore>,
    attempts: Arc<std::sync::atomic::AtomicUsize>,
    updates: mail::Receiver,
    task: tokio::task::JoinHandle<Result<()>>,
}

impl Computer {
    /// `opens` says for each attempt whether the second circuit can be reached.
    fn new(quiet: Duration, opens: Vec<bool>) -> Self {
        let (commands, mut command_rx) = queue::unbounded_channel();
        let (main, socket) = Peer::pair();
        let (opened, circuits) = queue::unbounded_channel();
        let (tx, updates) = mail::channel();
        let mailbox = Mailbox {
            tx,
            scheduled: Arc::new(AtomicBool::new(false)),
            waker: Waker::new(|| {}),
        };
        let gate = Arc::new(tokio::sync::Semaphore::new(1));
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (entry, count) = (gate.clone(), attempts.clone());
        let task = tokio::task::spawn_local(async move {
            let mut client = Client::new(socket, &mailbox);
            let mut reads = super::super::content::Reads::attach(&mut client);
            reads.quiet = quiet;
            let result = {
                let content = reads.serve(async || {
                    let attempt = count.fetch_add(1, Ordering::Relaxed);
                    let _entry = entry.acquire().await?;
                    anyhow::ensure!(opens.get(attempt) == Some(&true), "unreachable");
                    let (peer, socket) = Peer::pair();
                    opened.send(peer).unwrap();
                    Ok(Client::new(socket, &mailbox))
                });
                tokio::select! {
                    result = client.serve(&mut command_rx) => result,
                    _ = content => unreachable!("the main circuit still runs"),
                }
            };
            if let Err(error) = &result {
                reads.reject(&mailbox, &format!("{error:#}")).await;
            }
            result
        });
        Self {
            commands,
            main,
            circuits,
            gate,
            attempts,
            updates,
            task,
        }
    }

    fn ask(&self, id: u64, method: &'static str) {
        self.read(id, method, json!({"path":"a.png"}));
    }

    fn read(&self, id: u64, method: &'static str, params: Value) {
        self.commands
            .send(Command::Rpc(id, method, params))
            .unwrap();
    }

    fn picture(&self, id: u64, edge: u32) {
        self.read(id, "threads.readImage", json!({"edge":edge}));
    }

    fn older(&self, generation: u64) {
        self.commands
            .send(Command::Earlier(generation, "thread-1".into(), 90, 7))
            .unwrap();
    }

    async fn circuit(&mut self) -> Peer {
        tokio::time::timeout(Duration::from_secs(5), self.circuits.recv())
            .await
            .expect("a second circuit opens")
            .unwrap()
    }

    async fn update(&self) -> Update {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(update) = self.updates.try_recv() {
                    return update;
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("an update")
    }

    async fn replied(&self) -> u64 {
        match self.update().await {
            Update::Reply(id, _) => id,
            _ => panic!("expected a reply"),
        }
    }
}

const LONG: Duration = Duration::from_secs(60);

/// As the backend of a paired computer runs.
fn on_one_thread(test: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, test);
}

#[test]
fn large_reads_leave_the_main_circuit_free() {
    on_one_thread(async {
        let mut computer = Computer::new(LONG, vec![true]);
        computer.ask(1, "workspace.readFile");
        computer.picture(4, 4096);
        computer.ask(2, "threads.list");
        computer.ask(3, "threads.send");
        let mut content = computer.circuit().await;
        let picture = content.request().await;
        assert_eq!(picture["method"], "workspace.readFile");
        assert_eq!(content.request().await["method"], "threads.readImage");
        // Nothing waits for the reads: the main circuit answers while both are still on their way.
        for (id, method) in [(2, "threads.list"), (3, "threads.send")] {
            let request = computer.main.request().await;
            assert_eq!(request["method"], method);
            computer.main.reply(&request, json!({}));
            assert_eq!(computer.replied().await, id);
        }
        content.reply(&picture, json!({"kind":"image"}));
        assert_eq!(computer.replied().await, 1);
        drop(computer.commands);
        computer.task.await.unwrap().unwrap();
    });
}

#[test]
fn small_reads_do_not_wait_until_the_second_circuit_is_open() {
    on_one_thread(async {
        let mut computer = Computer::new(LONG, vec![true]);
        let gate = computer.gate.clone();
        let closed = gate.acquire().await.unwrap();
        // Text alone opens no second circuit.
        computer.older(1);
        computer.read(2, "workspace.readFile", json!({"path":"notes.md"}));
        assert_eq!(computer.main.request().await["method"], "threads.items");
        assert_eq!(computer.main.request().await["params"]["path"], "notes.md");
        assert_eq!(computer.attempts.load(Ordering::Relaxed), 0);
        computer.picture(3, 480);
        computer.picture(4, 4096);
        computer.older(5);
        assert_eq!(computer.main.request().await["params"]["edge"], 480);
        assert_eq!(computer.main.request().await["method"], "threads.items");
        drop(closed);
        let mut content = computer.circuit().await;
        assert_eq!(content.request().await["params"]["edge"], 4096);
        computer.picture(6, 480);
        computer.older(7);
        assert_eq!(content.request().await["params"]["edge"], 480);
        assert_eq!(content.request().await["method"], "threads.items");
        // A whole item can hold megabytes, and so can a picture without a size.
        computer.read(8, "threads.items", json!({"limit":1}));
        assert_eq!(content.request().await["params"]["limit"], 1);
        drop(computer.commands);
        computer.task.await.unwrap().unwrap();
    });
}

#[test]
fn a_failed_second_circuit_gives_its_reads_back() {
    on_one_thread(async {
        let mut computer = Computer::new(LONG, vec![true]);
        computer.ask(1, "workspace.readFile");
        computer.ask(2, "threads.readImage");
        let mut content = computer.circuit().await;
        let first = content.request().await;
        content.request().await;
        content.reply(&first, json!({}));
        assert_eq!(computer.replied().await, 1);
        drop(content);
        // Only the unanswered read is asked again, and later ones do not wait for a new circuit.
        let again = computer.main.request().await;
        assert_eq!(again["method"], "threads.readImage");
        computer.main.reply(&again, json!({}));
        assert_eq!(computer.replied().await, 2);
        computer.ask(3, "workspace.downloadFile");
        assert_eq!(
            computer.main.request().await["method"],
            "workspace.downloadFile"
        );
        drop(computer.commands);
        computer.task.await.unwrap().unwrap();
    });
}

#[test]
fn reads_use_the_main_circuit_when_no_second_one_opens() {
    on_one_thread(async {
        let mut computer = Computer::new(LONG, vec![false]);
        computer.ask(1, "workspace.readFile");
        let request = computer.main.request().await;
        assert_eq!(request["method"], "workspace.readFile");
        computer.main.reply(&request, json!({}));
        assert_eq!(computer.replied().await, 1);
        drop(computer.commands);
        computer.task.await.unwrap().unwrap();
    });
}

#[test]
fn a_quiet_second_circuit_closes_and_opens_again() {
    on_one_thread(async {
        let mut computer = Computer::new(Duration::from_millis(40), vec![true, true]);
        for id in 1..3 {
            computer.ask(id, "workspace.readFile");
            let mut content = computer.circuit().await;
            let request = content.request().await;
            // A read that takes longer than the quiet spell keeps the circuit.
            tokio::time::sleep(Duration::from_millis(120)).await;
            content.reply(&request, json!({}));
            assert_eq!(computer.replied().await, id);
            content.closed().await;
        }
        drop(computer.commands);
        computer.task.await.unwrap().unwrap();
    });
}

#[test]
fn a_lost_main_circuit_settles_every_read() {
    on_one_thread(async {
        let mut computer = Computer::new(LONG, vec![true]);
        for id in 1..4 {
            computer.ask(id, "workspace.readFile");
        }
        let mut content = computer.circuit().await;
        for _ in 1..4 {
            content.request().await;
        }
        computer.ask(9, "threads.list");
        computer.main.request().await;
        let Computer {
            main,
            updates,
            task,
            commands: _commands,
            ..
        } = computer;
        drop(main);
        assert!(task.await.unwrap().is_err());
        let mut settled = Vec::new();
        while let Ok(update) = updates.try_recv() {
            let Update::Rejected(id, code, _) = update else {
                panic!("expected a rejection");
            };
            assert_eq!(code, "delivery_unknown");
            settled.push(id);
        }
        settled.sort();
        assert_eq!(settled, [1, 2, 3, 9]);
    });
}
