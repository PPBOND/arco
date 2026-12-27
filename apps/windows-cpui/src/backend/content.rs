//! A second circuit to a paired computer for its large reads. Replies on one circuit arrive in the
//! order the host sent them, so a picture holds up every answer and event after it. The circuit opens
//! with the first picture or download and closes once it has been quiet for a while. A read that it
//! could not finish goes back to the main circuit, which serves it as if it had come there.
use super::{client::PendingRequests, *};
use std::time::Duration;
use tokio::time::{Instant as Clock, sleep, timeout, timeout_at};

const QUIET: Duration = Duration::from_secs(60);
/// How long opening may hold back a read that the main circuit could serve.
const OPEN: Duration = Duration::from_secs(5);
/// After a failure, reads stay on the main circuit for this long.
const PAUSE: Duration = Duration::from_secs(30);
/// The longest side of a small picture, in pixels.
const THUMBNAIL: u64 = 720;

/// How a read is served while the second circuit is closed. Opening takes several round trips.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Size {
    /// Text, which is through the main circuit before another one is open.
    Small,
    /// A small picture. More tend to follow, so the circuit opens beside it.
    Thumbnail,
    /// Worth the wait.
    Large,
}

fn size(command: &Command) -> Size {
    let Command::Rpc(_, method, params) = command else {
        return Size::Small;
    };
    let picture = match *method {
        // A read of one whole item defers nothing.
        "threads.items" if params["deferTerminalOutput"] != true => return Size::Large,
        "workspace.downloadFile" | "workspace.readAsset" => return Size::Large,
        "threads.readImage" => true,
        "workspace.readFile" => params["path"]
            .as_str()
            .is_some_and(crate::inline_images::candidate),
        _ => false,
    };
    match params["edge"].as_u64() {
        _ if !picture => Size::Small,
        Some(edge) if edge <= THUMBNAIL => Size::Thumbnail,
        _ => Size::Large,
    }
}

pub(super) struct Reads {
    asked: queue::UnboundedReceiver<Command>,
    back: queue::UnboundedSender<Command>,
    /// Waiting for the second circuit to open.
    held: std::collections::VecDeque<Command>,
    /// Sent on it and not answered yet.
    pending: PendingRequests,
    pub(super) quiet: Duration,
}

impl Reads {
    /// Takes over the large reads of a main circuit.
    pub(super) fn attach(main: &mut Client<'_>) -> Self {
        let (content, asked) = queue::unbounded_channel();
        let (back, returned) = queue::unbounded_channel();
        main.content = Some(content);
        main.returned = Some(returned);
        Self {
            asked,
            back,
            held: Default::default(),
            pending: PendingRequests::new(),
            quiet: QUIET,
        }
    }

    /// Runs beside the main circuit until that one ends.
    pub(super) async fn serve<'a>(&mut self, open: impl AsyncFn() -> Result<Client<'a>>) {
        while let Some(first) = self.asked.recv().await {
            let small = size(&first) == Size::Small;
            self.hold(first);
            if small {
                continue;
            }
            if let Some(mut client) = self.open(open()).await
                && self.exchange(&mut client).await.is_ok()
            {
                continue;
            }
            let sent = std::mem::take(&mut self.pending);
            let held = std::mem::take(&mut self.held);
            for command in sent.into_values().map(|(command, _)| command).chain(held) {
                self.hand_back(command);
            }
            let resume = Clock::now() + PAUSE;
            while let Ok(Some(command)) = timeout_at(resume, self.asked.recv()).await {
                self.hand_back(command);
            }
        }
    }

    async fn open<'a>(
        &mut self,
        opening: impl Future<Output = Result<Client<'a>>>,
    ) -> Option<Client<'a>> {
        let opening = timeout(OPEN, opening);
        tokio::pin!(opening);
        loop {
            tokio::select! {
                opened = &mut opening => return opened.ok()?.ok(),
                Some(command) = self.asked.recv() => self.hold(command),
            }
        }
    }

    /// Keeps a large read for the second circuit while that is not open. Others do not wait.
    fn hold(&mut self, command: Command) {
        if size(&command) == Size::Large {
            self.held.push_back(command);
        } else {
            self.hand_back(command);
        }
    }

    /// Returns once nothing was asked for a while, or with the error that ended the circuit.
    async fn exchange(&mut self, client: &mut Client<'_>) -> Result<()> {
        while let Some(command) = self.held.pop_front() {
            client.send_command(command, &mut self.pending).await?;
        }
        loop {
            let next = self.pending.values().filter_map(|(_, at)| *at).min();
            tokio::select! {
                packet = client.receive() => client.route_packet(packet?, &mut self.pending).await?,
                Some(command) = self.asked.recv() => {
                    client.send_command(command, &mut self.pending).await?;
                }
                _ = async { tokio::time::sleep_until(next.unwrap().into()).await }, if next.is_some() => {
                    client.expire_requests(&mut self.pending).await;
                }
                _ = sleep(self.quiet), if self.pending.is_empty() => return Ok(()),
            }
        }
    }

    fn hand_back(&self, command: Command) {
        // The main circuit is gone when this fails, and `reject` settles what is left.
        let _ = self.back.send(command);
    }

    /// The main circuit ended, so nothing asked here will be answered either.
    pub(super) async fn reject(mut self, mailbox: &Mailbox, reason: &str) {
        for (id, (command, _)) in self.pending {
            let code = if id == client::UNSENT {
                "not_sent"
            } else {
                "delivery_unknown"
            };
            connection::reject(mailbox, &command, code, reason).await;
        }
        for command in self.held {
            connection::reject(mailbox, &command, "not_sent", reason).await;
        }
        while let Ok(command) = self.asked.try_recv() {
            connection::reject(mailbox, &command, "not_sent", reason).await;
        }
    }
}

#[tokio::test]
async fn a_cancelled_busy_rejection_still_settles_the_unsent_read() {
    let (tx, updates) = mail::channel();
    let mailbox = Mailbox {
        tx,
        scheduled: Arc::new(AtomicBool::new(false)),
        waker: Waker::new(|| {}),
    };
    mailbox.post(Update::Failed("x".repeat(4 << 20))).await;
    let (outgoing, requests) = queue::unbounded_channel();
    let socket = || Socket::Channel {
        incoming: queue::unbounded_channel().1,
        outgoing: outgoing.clone(),
    };
    let mut reads = Reads::attach(&mut Client::new(socket(), &mailbox));
    let mut content = Client::new(socket(), &mailbox);
    for id in 1..=33 {
        reads
            .held
            .push_back(Command::Rpc(id, "threads.readImage", json!({})));
    }
    {
        let work = reads.exchange(&mut content);
        tokio::pin!(work);
        assert!(futures_util::poll!(&mut work).is_pending());
    }
    assert_eq!(requests.len(), 32);
    assert!(matches!(updates.try_recv(), Ok(Update::Failed(_))));
    reads.reject(&mailbox, "lost").await;
    let mut unsent = Vec::new();
    let mut sent = 0;
    for update in updates.try_iter() {
        match update {
            Update::Rejected(id, code, _) if code == "not_sent" => unsent.push(id),
            Update::Rejected(_, code, _) if code == "delivery_unknown" => sent += 1,
            _ => panic!("expected a read failure"),
        }
    }
    assert_eq!(unsent, [33]);
    assert_eq!(sent, 32);
}
