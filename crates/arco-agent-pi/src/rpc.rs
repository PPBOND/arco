//! One `pi --mode rpc` process: commands with their replies, and everything else it reports.

use std::{
    collections::HashMap,
    ffi::OsString,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use arco_agent_api::{
    AgentError, Result, WireLog, detection,
    process::{Process, SpawnSpec, Stdout},
};
use arco_proto::rpc::ErrorCode;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::string;

/// Reports that wait to be handled. A full queue holds back Pi's output.
const REPORTS: usize = 1024;

pub(crate) enum Report {
    Event(Value),
    /// The process is gone. `None` when it ended in order.
    Closed(Option<String>),
}

#[derive(Default)]
struct Waiting {
    replies: HashMap<String, oneshot::Sender<Result<Value>>>,
    closed: Option<String>,
}

pub(crate) struct Rpc {
    pub process: Process,
    waiting: Mutex<Waiting>,
    next: AtomicU64,
}

/// A command whose reply is still to come.
pub(crate) struct Reply {
    id: String,
    receiver: oneshot::Receiver<Result<Value>>,
}

impl Reply {
    async fn get(&mut self) -> Result<Value> {
        (&mut self.receiver)
            .await
            .map_err(|_| unavailable("Pi closed before it answered"))?
    }

    /// The line was written. Only an explicit refusal proves the prompt did not arrive.
    pub async fn prompt(&mut self) -> Result<Value> {
        self.get().await.map_err(|error| {
            if error.code == ErrorCode::AgentUnavailable {
                AgentError::new(
                    ErrorCode::DeliveryUnknown,
                    format!(
                        "Pi did not confirm delivery. Check the session before retrying. {error}"
                    ),
                )
            } else {
                error
            }
        })
    }
}

impl Rpc {
    pub async fn start(spec: SpawnSpec) -> Result<(Arc<Self>, mpsc::Receiver<Report>)> {
        let (process, stdout) = Process::start(launch(spec), Arc::new(WireLog::default()))
            .await
            .map_err(|error| unavailable(format!("Could not start Pi: {error}")))?;
        let rpc = Arc::new(Self {
            process,
            waiting: Mutex::default(),
            next: AtomicU64::new(1),
        });
        let (reports, receiver) = mpsc::channel(REPORTS);
        // A cancelled launch or handoff must not leave a silent process owning itself.
        tokio::spawn(Self::receive(Arc::downgrade(&rpc), stdout, reports));
        Ok((rpc, receiver))
    }

    async fn receive(weak: Weak<Self>, mut stdout: Stdout, reports: mpsc::Sender<Report>) {
        let mut failure = None;
        while let Some(line) = stdout.recv().await {
            let line = match line {
                Ok(line) => line,
                Err(error) => {
                    failure = Some(error.to_string());
                    break;
                }
            };
            let Ok(record) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if record["type"] == "response" {
                let Some(rpc) = weak.upgrade() else {
                    return;
                };
                rpc.settle(&record);
            } else if reports.send(Report::Event(record)).await.is_err() {
                return;
            }
        }
        let Some(rpc) = weak.upgrade() else {
            return;
        };
        if failure.is_none() {
            let detail = rpc.process.exit_detail().await;
            failure = match rpc.process.stop().await {
                Ok(status) if status.success() => None,
                Ok(_) if !detail.is_empty() => Some(format!("Pi closed{detail}")),
                Ok(status) => Some(format!("Pi closed ({status})")),
                Err(error) => Some(error.to_string()),
            };
        }
        let left = {
            let mut waiting = rpc.waiting.lock().unwrap();
            waiting.closed = Some(failure.clone().unwrap_or_else(|| "Pi closed".into()));
            std::mem::take(&mut waiting.replies)
        };
        let reason = failure.clone().unwrap_or_else(|| "Pi closed".into());
        for reply in left.into_values() {
            let _ = reply.send(Err(unavailable(reason.clone())));
        }
        let _ = reports.send(Report::Closed(failure)).await;
    }

    fn settle(&self, record: &Value) {
        let Some(id) = string(record, "id") else {
            return;
        };
        let Some(reply) = self.waiting.lock().unwrap().replies.remove(id) else {
            return;
        };
        let _ = reply.send(match record["success"].as_bool() {
            Some(true) => Ok(record["data"].clone()),
            Some(false) => Err(refusal(
                string(record, "error").unwrap_or("Pi refused the command"),
            )),
            None => Err(unavailable("Pi returned an invalid command response")),
        });
    }

    /// Sends a command. Pi has it once this returns, and answers through the reply.
    pub async fn send(&self, mut command: Value) -> Result<Reply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        command["id"] = json!(id);
        let (sender, receiver) = oneshot::channel();
        {
            let mut waiting = self.waiting.lock().unwrap();
            if let Some(reason) = &waiting.closed {
                return Err(unavailable(reason.clone()));
            }
            waiting.replies.insert(id.clone(), sender);
        }
        if let Err(error) = self.process.send_line(command.to_string()).await {
            self.waiting.lock().unwrap().replies.remove(&id);
            let detail = self.process.exit_detail().await;
            return Err(unavailable(if detail.is_empty() {
                error.to_string()
            } else {
                format!("Pi closed{detail}")
            }));
        }
        Ok(Reply { id, receiver })
    }

    pub fn forget(&self, reply: Reply) {
        self.waiting.lock().unwrap().replies.remove(&reply.id);
    }

    pub async fn call(&self, command: Value, deadline: Duration) -> Result<Value> {
        let name = string(&command, "type").unwrap_or_default().to_owned();
        let mut reply = self.send(command).await?;
        tokio::time::timeout(deadline, reply.get())
            .await
            .map_err(|_| unavailable(format!("Pi did not answer {name}")))?
    }

    /// The answer to a question that an extension asked.
    pub async fn answer(&self, id: &str, mut answer: Value) -> Result<()> {
        answer["type"] = json!("extension_ui_response");
        answer["id"] = json!(id);
        self.process
            .send_line(answer.to_string())
            .await
            .map_err(|error| unavailable(error.to_string()))
    }
}

pub(crate) fn unavailable(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::AgentUnavailable, message)
}

/// Pi's words when no credentials fit the model, which a sign-in settles.
pub(crate) fn needs_sign_in(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "no api key",
        "api key not found",
        "no credentials",
        "not logged in",
        "/login",
        "unauthorized",
        "authentication_error",
        "invalid api key",
    ]
    .iter()
    .any(|words| message.contains(words))
}

fn refusal(message: &str) -> AgentError {
    let code = if needs_sign_in(message) {
        ErrorCode::AuthRequired
    } else if message.contains("compaction is in progress") {
        ErrorCode::Busy
    } else {
        ErrorCode::BadRequest
    };
    AgentError::new(code, message)
}

/// npm starts a program on Windows through a batch file. Its script runs without the command
/// interpreter, which would stay as one more process and rewrite some arguments.
pub(crate) fn launch(mut spec: SpawnSpec) -> SpawnSpec {
    if let Some((node, script)) = detection::npm_script(&spec.program) {
        spec.program = node;
        spec.args.insert(0, OsString::from(script));
    }
    spec
}
