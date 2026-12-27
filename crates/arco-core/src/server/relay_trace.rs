use super::{DesktopFrame, RpcRequest, ServerEvent};
use std::io::Write;
use std::time::Instant;

/// Opt-in stderr diagnostics. One clock per established RPC circuit.
#[derive(Clone, Copy)]
pub(super) struct Trace {
    circuit: u64,
    start: Instant,
}

impl Trace {
    pub(super) fn new(circuit: u64) -> Option<Self> {
        (std::env::var_os("ARCO_RELAY_TRACE").as_deref() == Some("1".as_ref())).then(|| Self {
            circuit,
            start: Instant::now(),
        })
    }

    fn log(self, fields: std::fmt::Arguments<'_>) {
        let _ = writeln!(
            std::io::stderr().lock(),
            "relay_trace circuit={} t_us={} {fields}",
            self.circuit,
            self.start.elapsed().as_micros()
        );
    }

    pub(super) fn request(self, stage: &str, req: &RpcRequest) {
        // A peer controls the method string. Print only known operation names.
        let method = match req.method.as_str() {
            m @ ("app.presence"
            | "app.ping"
            | "threads.relayActions"
            | "threads.respond"
            | "threads.interrupt"
            | "threads.open"
            | "threads.items"
            | "threads.readImage"
            | "threads.list"
            | "threads.raw"
            | "workspace.readFile"
            | "workspace.readAsset"
            | "workspace.inlineImage"
            | "workspace.imageSizes"
            | "workspace.gitDiff"
            | "workspace.gitReview"
            | "workflows.get"
            | "workflows.list"
            | "projects.list"
            | "agents.list"
            | "prefs.get"
            | "prefs.set") => m,
            _ => "other",
        };
        self.log(format_args!("stage={stage} id={} method={method}", req.id));
    }

    pub(super) fn writing(self, label: String, bytes: usize) {
        self.log(format_args!("stage=write {label} bytes={bytes}"));
    }

    pub(super) fn wrote(self, ok: bool) {
        self.log(format_args!("stage=written ok={ok}"));
    }
}

pub(super) fn label(frame: &DesktopFrame) -> String {
    match frame {
        DesktopFrame::Reply(reply) => {
            format!("id={}", reply.id())
        }
        DesktopFrame::Event(event) => {
            let kind = match &**event {
                ServerEvent::Thread { event, .. } => {
                    use arco_proto::ThreadEvent::*;
                    match event {
                        ItemAdded { .. } => "thread.item_added",
                        ItemUpdated { .. } => "thread.item_updated",
                        TextDelta { .. } => "thread.text_delta",
                        Summary { .. } => "thread.summary",
                        Options { .. } => "thread.options",
                        Commands { .. } => "thread.commands",
                        Usage { .. } => "thread.usage",
                        Queue { .. } => "thread.queue",
                    }
                }
                ServerEvent::AppResync { .. } => "app.resync",
                ServerEvent::ThreadCompleted { .. } => "thread.completed",
                ServerEvent::ThreadsUpserted { .. } => "threads.upserted",
                ServerEvent::ThreadsRemoved { .. } => "threads.removed",
                ServerEvent::AgentsUpdated { .. } => "agents.updated",
                ServerEvent::AgentChanged { .. } => "agents.changed",
                ServerEvent::SignInChanged { .. } => "agents.signIn",
                ServerEvent::HarnessesUpdated { .. } => "harnesses.updated",
                ServerEvent::SettingsChanged { .. } => "settings.changed",
                ServerEvent::ProjectsUpdated { .. } => "projects.updated",
                ServerEvent::IndexProgress { .. } => "index.progress",
                ServerEvent::RemoteUpdated { .. } => "remote.updated",
                ServerEvent::WorkflowUpdated { .. } => "workflows.updated",
                ServerEvent::AppNavigate { .. } => "app.navigate",
                ServerEvent::VoiceProgress { .. } => "voice.progress",
                ServerEvent::UpdateProgress { .. } => "update.progress",
            };
            format!("event={kind}")
        }
    }
}
