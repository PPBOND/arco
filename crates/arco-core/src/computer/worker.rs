//! One lazily started worker per active turn. Dropping the turn signal cancels
//! approvals, downloads and in-flight driver calls without polling sessions.
use super::*;
use tokio::sync::{mpsc, oneshot, watch};

struct Request {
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
    pub(crate) fn new(root: PathBuf, label: String, mut revoked: watch::Receiver<()>) -> Self {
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
                _=serve(root,label,rx,stop)=>{}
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
    label: String,
    mut rx: mpsc::Receiver<Request>,
    stop: watch::Sender<()>,
) {
    let mut access = None;
    loop {
        let incoming = if access.is_some() {
            match tokio::time::timeout(IDLE, rx.recv()).await {
                Ok(msg) => msg,
                Err(_) => {
                    access = None;
                    rx.recv().await
                }
            }
        } else {
            rx.recv().await
        };
        let Some(Request {
            mut params,
            mut answer,
            cancelled,
        }) = incoming
        else {
            return;
        };
        let result = {
            let action = tokio::time::timeout(
                Duration::from_secs(110),
                call(&mut access, &root, &label, &mut params, &stop),
            );
            tokio::pin!(action);
            tokio::select! {
                biased;
                _=cancelled=>None,
                _=answer.closed()=>None,
                result=&mut action=>Some(result),
            }
        };
        // Cancellation belongs to this request. Drop any half-completed
        // driver exchange but keep the turn available for a fresh request.
        let Some(result) = result else {
            access = None;
            continue;
        };
        let reply = match result {
            Ok(Ok(value)) => value,
            Ok(Err(e)) => {
                if access.as_ref().is_some_and(|a| a.driver.closed()) {
                    access = None;
                }
                error(&e.to_string())
            }
            Err(_) => {
                access = None;
                error("Computer Use timed out")
            }
        };
        // A disconnected client must not leave an input grant behind.
        if answer.send(reply).is_err() {
            access = None;
        }
    }
}
