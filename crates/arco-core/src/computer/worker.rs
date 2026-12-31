//! One lazily started worker per active turn. Dropping the turn signal cancels
//! startup and in-flight driver calls without polling sessions.
use super::*;
use tokio::sync::{mpsc, oneshot, watch};

struct Request {
    deadline: tokio::time::Instant,
    params: Value,
    answer: oneshot::Sender<Value>,
    cancelled: oneshot::Receiver<()>,
}

pub(crate) struct Connection {
    tx: mpsc::Sender<Request>,
    pending: Option<(Value, oneshot::Sender<()>)>,
    lifetime: Option<oneshot::Sender<()>>,
}

pub(crate) fn error(text: &str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":text}]})
}

impl Connection {
    pub(crate) fn new(
        root: PathBuf,
        mut revoked: watch::Receiver<()>,
        review: Review,
        agent: String,
    ) -> Self {
        let (lifetime, ended) = oneshot::channel();
        // One slot for a cancelled request the worker has not yet dequeued
        // and one for its replacement. Only one request can be live.
        let (tx, rx) = mpsc::channel(2);
        tokio::spawn(async move {
            let (stop, mut stopped) = watch::channel(());
            tokio::select! {
                biased;
                _=ended=>{},
                _=revoked.changed()=>{},
                _=stopped.changed()=>{},
                _=serve(root,rx,stop,review,&agent)=>{}
            }
        });
        Self {
            tx,
            pending: None,
            lifetime: Some(lifetime),
        }
    }

    pub(crate) fn stop(&mut self) {
        // Keep the closed connection as the stop marker for this turn.
        self.lifetime = None;
    }

    pub(crate) fn cancel(&mut self, id: &Value) {
        if self
            .pending
            .as_ref()
            .is_some_and(|(active, _)| active == id)
        {
            self.pending = None;
        }
    }

    pub(crate) fn request(
        &mut self,
        id: &Value,
        params: Value,
    ) -> Result<oneshot::Receiver<Value>> {
        ensure!(
            self.lifetime.is_some(),
            "Computer Use stopped. Start a new turn."
        );
        if params["name"] == "session_stop" {
            ensure!(
                params
                    .get("arguments")
                    .is_none_or(|a| a.as_object().is_some_and(|o| o.is_empty())),
                "Invalid stop arguments"
            );
            self.stop();
            let (answer, result) = oneshot::channel();
            let _ = answer.send(
                json!({"content":[{"type":"text","text":"Desktop access stopped for this turn."}]}),
            );
            return Ok(result);
        }
        ensure!(
            self.pending
                .as_ref()
                .is_none_or(|(_, cancel)| cancel.is_closed()),
            "Computer Use is busy"
        );
        let (cancel, cancelled) = oneshot::channel();
        let (answer, result) = oneshot::channel();
        self.tx
            .try_send(Request {
                deadline: tokio::time::Instant::now() + Duration::from_secs(110),
                params,
                answer,
                cancelled,
            })
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => anyhow::anyhow!("Computer Use is busy"),
                mpsc::error::TrySendError::Closed(_) => {
                    anyhow::anyhow!("Computer Use stopped. Start a new turn.")
                }
            })?;
        self.pending = Some((id.clone(), cancel));
        Ok(result)
    }
}

async fn serve(
    root: PathBuf,
    mut rx: mpsc::Receiver<Request>,
    stop: watch::Sender<()>,
    review: Review,
    agent: &str,
) {
    use DesktopState::*;
    let mut access: Option<Access> = None;
    loop {
        let incoming = if let Some(active) = &mut access {
            if active.owner.state() == Releasing {
                active.observation = None;
                if let Some(driver) = active.driver.take()
                    && driver.release().await.is_err()
                {
                    return;
                }
                active.owner.released();
            }
            if active.owner.state() == User {
                tokio::select! {
                    biased;
                    _ = active.owner.leave(User) => continue,
                    msg = rx.recv() => msg,
                }
            } else {
                tokio::select! {
                    biased;
                    _ = active.owner.leave(Agent) => continue,
                    msg = rx.recv() => msg,
                    _ = tokio::time::sleep(IDLE) => {
                        access = None;
                        continue;
                    }
                }
            }
        } else {
            rx.recv().await
        };
        let Some(Request {
            deadline,
            mut params,
            mut answer,
            mut cancelled,
        }) = incoming
        else {
            return;
        };
        if answer.is_closed()
            || !matches!(
                cancelled.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            )
        {
            continue;
        }
        let (name, args) = match prepare(&mut access, &root, &mut params, &stop, agent, review) {
            Ok(request) => request,
            Err(reason) => {
                let _ = answer.send(error(&reason.to_string()));
                continue;
            }
        };
        let active = access.as_mut().unwrap();
        if active.owner.state() == User {
            tokio::select! {
                biased;
                _ = &mut cancelled => continue,
                _ = answer.closed() => continue,
                _ = active.owner.leave(User) => {},
                _ = tokio::time::sleep_until(deadline.min(tokio::time::Instant::now()+Duration::from_secs(45))) => {
                    let _ = answer.send(error("User is using the desktop. Wait with desktop_observe. Do not repeat input."));
                    continue;
                }
            }
        }
        let result = {
            let release = active.owner.leave(Agent);
            let action = tokio::time::timeout_at(deadline, active.run(&root, review, name, args));
            tokio::pin!(action);
            tokio::select! {
                biased;
                _=release=>{
                    let _ = answer.send(error("User took over. An action may have run. Wait with desktop_observe and inspect before acting."));
                    continue;
                }
                _=cancelled=>None,
                _=answer.closed()=>None,
                result=&mut action=>Some(result),
            }
        };
        // Retire the exchange, never the user's hold. Only turn end, Stop or
        // idle expiry in agent mode releases the exclusive desktop lock.
        let reply = match result {
            Some(Ok(Ok(value))) => Some(value),
            Some(Ok(Err(e))) => Some(error(&e.to_string())),
            Some(Err(_)) => Some(error("Computer Use timed out")),
            None => None,
        };
        if reply.is_none_or(|reply| answer.send(reply).is_err())
            || active.driver.as_ref().is_some_and(|driver| driver.closed())
        {
            active.observation = None;
            if let Some(driver) = active.driver.take()
                && driver.release().await.is_err()
            {
                return;
            }
        }
    }
}
