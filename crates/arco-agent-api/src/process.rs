use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsString,
    future::Future,
    io,
    path::PathBuf,
    process::ExitStatus,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use arco_proto::RawDirection;
use serde_json::json;
use tokio::{
    io::{
        AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt,
        BufReader,
    },
    sync::{mpsc, oneshot, watch},
};

use crate::WireLog;

#[cfg(target_os = "linux")]
mod appimage;
#[cfg(target_os = "linux")]
pub use appimage::remove_appimage_environment;
#[cfg(unix)]
#[path = "process/unix.rs"]
mod platform;
#[cfg(windows)]
#[path = "process/windows.rs"]
mod platform;
#[cfg(windows)]
pub use platform::handle_packaged_launch;

const GRACE_PERIOD: Duration = Duration::from_millis(300);

#[derive(Debug, Clone)]
pub struct SpawnSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    /// The agent inherits the environment with these overrides. Values are masked in the log.
    pub env: BTreeMap<OsString, OsString>,
}

impl SpawnSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: BTreeMap::new(),
        }
    }
}

pub type Stdout = mpsc::Receiver<io::Result<String>>;

/// A live process identity: its id and a platform start marker that guards against id reuse.
pub type ProcessIdentity = (u32, u64);

/// Bind local desktop approvals to the actual process, including its creation time.
#[cfg(windows)]
fn desktop_process(pid: u32) -> Option<(PathBuf, u64)> {
    let birth = platform::live_start(pid).ok()??;
    Some((platform::image_path(pid)?, birth))
}

// A stdio-only ACP agent can discover the relay after the first prompt.
// Exclude only the verified relay itself, never its descendants or a reused PID.
static RELAYS: std::sync::LazyLock<Mutex<HashSet<ProcessIdentity>>> =
    std::sync::LazyLock::new(Default::default);

pub struct RelayProcess(ProcessIdentity);
impl RelayProcess {
    pub fn register(pid: u32) -> Option<Self> {
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        #[cfg(windows)]
        let (image, birth) = desktop_process(pid)?;
        #[cfg(unix)]
        let (image, birth) = platform::relay_image(pid)?;
        if image != std::env::current_exe().ok()? || birth == 0 {
            return None;
        }
        let identity = (pid, birth);
        let inserted = RELAYS.lock().unwrap().insert(identity);
        // Dropping a guard acquires RELAYS. Never construct it for a duplicate.
        inserted.then(|| Self(identity))
    }
}

impl Drop for RelayProcess {
    fn drop(&mut self) {
        RELAYS.lock().unwrap().remove(&self.0);
    }
}

struct WriteLine {
    text: String,
    done: oneshot::Sender<io::Result<()>>,
}

pub struct Process {
    pid: u32,
    tree: Arc<platform::Tree>,
    stdin: Mutex<Option<mpsc::Sender<WriteLine>>>,
    exited: watch::Receiver<Option<std::result::Result<ExitStatus, Arc<io::Error>>>>,
    stderr: Arc<WireLog>,
    stderr_drained: watch::Receiver<bool>,
    log: Arc<WireLog>,
    before_first_prompt: OnceLock<HashSet<ProcessIdentity>>,
}

fn logged_args(args: &[OsString]) -> Vec<std::borrow::Cow<'_, str>> {
    let mut hide = false;
    args.iter()
        .map(|arg| {
            let text = arg.to_string_lossy();
            let redact =
                hide || text.starts_with("mcp_servers.") || text.starts_with("--mcp-config=");
            hide = text == "--mcp-config";
            if redact {
                "<redacted MCP configuration>".into()
            } else {
                text
            }
        })
        .collect()
}

impl Process {
    /// Launches a native executable. The caller must be on a Tokio runtime.
    /// Consume stdout concurrently, or drop its receiver to drain it to the log alone.
    pub fn spawn(spec: SpawnSpec, log: Arc<WireLog>) -> io::Result<(Self, Stdout)> {
        log.record(
            RawDirection::Spawn,
            json!({
                "program": spec.program.as_os_str().to_string_lossy(),
                "args": logged_args(&spec.args),
                "cwd": spec.cwd.as_ref().map(|cwd| cwd.as_os_str().to_string_lossy()),
                "env": spec.env.keys().map(|key| (key.to_string_lossy(), "<redacted>"))
                    .collect::<BTreeMap<_, _>>(),
            })
            .to_string(),
        );
        Self::start_transport(spec, log, MAX_LINE, 128, false)
    }

    /// Probes never publish a transcript. Bound each line before allocating a
    /// complete response and keep at most two unread messages in the channel.
    pub fn spawn_probe(spec: SpawnSpec) -> io::Result<(Self, Stdout)> {
        Self::start_transport(spec, Arc::new(WireLog::new(0)), PROBE_LINE, 2, false)
    }

    /// A private tool may return screenshots. Do not inherit the agent's credentials or
    /// retain any protocol traffic in the wire log.
    pub fn spawn_isolated(spec: SpawnSpec) -> io::Result<(Self, Stdout)> {
        Self::start_transport(spec, Arc::new(WireLog::new(0)), TOOL_LINE, 2, true)
    }

    fn start_transport(
        spec: SpawnSpec,
        log: Arc<WireLog>,
        line_limit: usize,
        capacity: usize,
        isolated: bool,
    ) -> io::Result<(Self, Stdout)> {
        let child = platform::spawn(spec, isolated)?;
        let tree = Arc::new(child.tree);
        let (stdin, writes) = mpsc::channel(32);
        let (stdout, lines) = mpsc::channel(capacity);
        let (exit, exited) = watch::channel(None);

        tokio::spawn(write_lines(
            child.stdin,
            writes,
            Arc::clone(&log),
            STALLED_WRITE,
        ));
        tokio::spawn(read_lines(
            child.stdout,
            Some(stdout),
            Arc::clone(&log),
            RawDirection::Received,
            line_limit,
        ));
        let stderr = Arc::new(WireLog::new(16 * 1024));
        let tail = stderr.clone();
        let stderr_log = log.clone();
        let (drained, stderr_drained) = watch::channel(false);
        tokio::spawn(async move {
            read_stderr(child.stderr, stderr_log, tail).await;
            drained.send_replace(true);
        });

        let live_tree = Arc::clone(&tree);
        tokio::spawn(async move {
            let status = child.wait.await;
            let _ = live_tree.terminate();
            exit.send_replace(Some(status.map_err(Arc::new)));
        });

        Ok((
            Self {
                pid: child.pid,
                tree,
                stdin: Mutex::new(Some(stdin)),
                exited,
                stderr,
                stderr_drained,
                log,
                before_first_prompt: OnceLock::new(),
            },
            lines,
        ))
    }

    /// [`Process::spawn`] on the blocking pool. Creating a process takes milliseconds of system
    /// calls (about 10 ms on Windows), which would otherwise stall a runtime worker. If the caller
    /// stops waiting, the started process is dropped and so terminated.
    pub async fn start(spec: SpawnSpec, log: Arc<WireLog>) -> io::Result<(Self, Stdout)> {
        tokio::task::spawn_blocking(move || Self::spawn(spec, log))
            .await
            .map_err(io::Error::other)?
    }

    pub fn id(&self) -> u32 {
        self.pid
    }

    pub fn has_exited(&self) -> bool {
        self.exited.borrow().is_some()
    }

    /// Processes the agent started that are still alive, excluding the agent itself.
    pub fn descendants(&self) -> Vec<ProcessIdentity> {
        self.listed_descendants().unwrap_or_default()
    }

    pub fn child_launches(&self) -> Vec<(String, i64)> {
        let Some(initial) = self.before_first_prompt.get() else {
            return Vec::new();
        };
        self.descendants()
            .into_iter()
            .filter(|id| id.1 != 0 && !initial.contains(id))
            .filter_map(|(pid, birth)| platform::launch(pid, birth))
            .collect()
    }

    /// `None` when the process tree cannot be listed right now.
    fn listed_descendants(&self) -> Option<Vec<ProcessIdentity>> {
        if self.has_exited() {
            return Some(Vec::new());
        }
        let mut members = self.tree.members(self.pid).ok()?;
        let relays = RELAYS.lock().unwrap();
        members.retain(|id| id.0 != self.pid && !relays.contains(id));
        Some(members)
    }

    pub fn begin_user_work(&self) {
        self.before_first_prompt
            .get_or_init(|| self.descendants().into_iter().collect());
    }

    /// A tree that cannot be listed may still hold background work, so it counts as one process
    /// and the runtime is not released while that lasts.
    pub fn background_processes(&self) -> usize {
        self.before_first_prompt.get().map_or(0, |initial| {
            self.listed_descendants().map_or(1, |members| {
                members
                    .into_iter()
                    .filter(|member| !initial.contains(member))
                    .count()
            })
        })
    }

    /// Explicit desktop exit only. Keep the stricter counts for detach and idle eviction.
    pub fn exit_background_count(&self, codex: bool) -> Option<usize> {
        let Some(initial) = self.before_first_prompt.get() else {
            return Some(0);
        };
        let members = self.listed_descendants()?;
        if members.iter().all(|id| initial.contains(id)) {
            return Some(0);
        }
        #[cfg(windows)]
        let members = if codex {
            let mut members = members;
            platform::exclude_codex_hosts(self.pid, &mut members);
            members
        } else {
            members
        };
        #[cfg(not(windows))]
        let _ = codex;
        Some(members.iter().filter(|id| !initial.contains(id)).count())
    }

    pub fn wire_log(&self) -> Arc<WireLog> {
        Arc::clone(&self.log)
    }

    pub async fn exit_detail(&self) -> String {
        let Ok(Ok(status)) = tokio::time::timeout(GRACE_PERIOD, self.wait()).await else {
            return String::new();
        };
        let mut drained = self.stderr_drained.clone();
        let _ = tokio::time::timeout(GRACE_PERIOD, drained.wait_for(|done| *done)).await;
        let mut entries = self.stderr.snapshot();
        if entries.len() > 8 {
            entries.drain(..entries.len() - 8);
        }
        let mut result = format!(" ({status})");
        for entry in entries {
            result.push('\n');
            result.push_str(&redact_stderr_line(&entry.text));
        }
        result
    }

    /// Enqueues a line without its terminator and waits for the write to complete.
    /// Once enqueued, a write still runs if the waiting future is cancelled.
    pub async fn send_line(&self, line: impl Into<String>) -> io::Result<()> {
        self.send_line_with_receipt(line.into(), || {}).await
    }

    /// Notify the caller when the writer owns the line, before waiting for the pipe.
    pub(crate) async fn send_line_with_receipt(
        &self,
        text: String,
        enqueued: impl FnOnce(),
    ) -> io::Result<()> {
        if text.contains(['\r', '\n']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "send_line accepts exactly one line without a terminator",
            ));
        }
        let stdin = self
            .stdin
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(stdin_closed)?;
        let (done, written) = oneshot::channel();
        stdin
            .send(WriteLine { text, done })
            .await
            .map_err(|_| stdin_closed())?;
        enqueued();
        drop(stdin);
        written.await.map_err(|_| stdin_closed())?
    }

    pub fn close_stdin(&self) {
        self.stdin.lock().unwrap().take();
    }

    /// What the process wrote to its error output, once it has ended.
    pub async fn stderr_text(&self) -> String {
        let mut drained = self.stderr_drained.clone();
        let _ = tokio::time::timeout(GRACE_PERIOD, drained.wait_for(|done| *done)).await;
        let lines = self.stderr.snapshot();
        let lines: Vec<_> = lines.into_iter().map(|entry| entry.text).collect();
        lines.join("\n")
    }

    /// Waits for the process status. Pipe readers may still be draining buffered output.
    pub fn wait(&self) -> impl Future<Output = io::Result<ExitStatus>> + Send + 'static {
        let mut exited = self.exited.clone();
        async move {
            let result = exited
                .wait_for(Option::is_some)
                .await
                .map_err(io::Error::other)?;
            match result.as_ref().unwrap() {
                Ok(status) => Ok(*status),
                Err(error) => Err(match error.raw_os_error() {
                    Some(code) => io::Error::from_raw_os_error(code),
                    None => io::Error::new(error.kind(), Arc::clone(error)),
                }),
            }
        }
    }

    pub async fn stop(&self) -> io::Result<ExitStatus> {
        self.close_stdin();
        match tokio::time::timeout(GRACE_PERIOD, self.wait()).await {
            Ok(result) => result,
            Err(_) => self.kill().await,
        }
    }

    pub async fn kill(&self) -> io::Result<ExitStatus> {
        self.close_stdin();
        self.tree.terminate()?;
        self.wait().await
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.tree.terminate();
    }
}

/// Whether a variable decides which code runs or whom it trusts. Neither a sign-in nor an MCP server
/// has a need to set one.
pub fn decides_code(variable: &str) -> bool {
    let name = variable.to_ascii_uppercase();
    ["LD_", "DYLD_", "SSL_CERT_", "PYTHON", "NODE_"]
        .iter()
        .any(|start| name.starts_with(start))
        || name.ends_with("_PROXY")
        || matches!(
            name.as_str(),
            "PATH" | "PATHEXT" | "COMSPEC" | "BASH_ENV" | "ENV" | "SHELL" | "PERL5OPT" | "RUBYOPT"
        )
}

/// What a short command printed, and how it ended.
#[derive(Debug)]
pub struct Output {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Runs a command of an agent that answers and exits, such as `--version`. It gets no input.
pub async fn run(spec: SpawnSpec, deadline: Duration) -> io::Result<Output> {
    let log = Arc::new(WireLog::new(256 * 1024));
    let (process, mut stdout) = Process::start(spec, log).await?;
    process.close_stdin();
    let mut lines = String::new();
    let read = async {
        while let Some(line) = stdout.recv().await {
            lines.push_str(&line?);
            lines.push('\n');
        }
        process.wait().await
    };
    let status = match tokio::time::timeout(deadline, read).await {
        Ok(status) => status?,
        Err(_) => {
            let _ = process.kill().await;
            return Err(io::ErrorKind::TimedOut.into());
        }
    };
    Ok(Output {
        status,
        stdout: lines,
        stderr: process.stderr_text().await,
    })
}

fn stdin_closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "agent stdin is closed")
}

fn stalled_write() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "the agent stopped reading its input",
    )
}

/// An agent that has not read its input for this long is no longer reading it. The write fails,
/// stdin closes and writes still queued behind it are dropped, so a stop or approval waiting for
/// the session is not held up behind it forever.
const STALLED_WRITE: Duration = Duration::from_secs(60);

async fn write_lines(
    mut stdin: impl AsyncWrite + Unpin,
    mut writes: mpsc::Receiver<WriteLine>,
    log: Arc<WireLog>,
    stalled: Duration,
) {
    while let Some(WriteLine { text, done }) = writes.recv().await {
        let mut bytes = Vec::with_capacity(text.len() + 1);
        bytes.extend_from_slice(text.as_bytes());
        bytes.push(b'\n');
        log.record(RawDirection::Sent, text);
        let result = async {
            for chunk in bytes.chunks(64 * 1024) {
                tokio::time::timeout(stalled, stdin.write_all(chunk))
                    .await
                    .map_err(|_| stalled_write())??;
            }
            tokio::time::timeout(stalled, stdin.flush())
                .await
                .map_err(|_| stalled_write())?
        }
        .await;
        let failed = result.is_err();
        let _ = done.send(result);
        if failed {
            break;
        }
    }
}

/// The longest stdout line kept, far above any image or tool result an agent sends in one message.
const TOOL_LINE: usize = 24 << 20;
const PROBE_LINE: usize = (2 << 20) + 1;
const MAX_LINE: usize = 256 << 20;
/// The longest stderr line kept. Progress output that never ends a line stays within this.
const MAX_STDERR_LINE: usize = 1 << 20;

/// Reads lines of at most `limit` bytes; the rest of a longer line is discarded, so output that
/// never ends a line cannot grow without bound.
async fn read_lines(
    reader: impl AsyncRead + Unpin,
    mut stdout: Option<mpsc::Sender<io::Result<String>>>,
    log: Arc<WireLog>,
    direction: RawDirection,
    limit: usize,
) {
    let strict = matches!(limit, PROBE_LINE | TOOL_LINE);
    let mut reader = BufReader::new(reader);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let mut read = (&mut reader)
            .take(limit as u64)
            .read_until(b'\n', &mut bytes)
            .await;
        if read
            .as_ref()
            .is_ok_and(|&count| count == limit && bytes.last() != Some(&b'\n'))
        {
            if strict {
                if let Some(sender) = stdout {
                    let _ = sender
                        .send(Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "MCP response too large",
                        )))
                        .await;
                }
                break;
            }
            read = skip_line(&mut reader).await.map(|()| limit);
        }
        match read {
            Ok(0) => break,
            Err(error) => {
                if let Some(stdout) = stdout {
                    let _ = stdout.send(Err(error)).await;
                }
                break;
            }
            Ok(_) => {}
        }
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        // Keep small buffers for the next line, but don't pin a tool's peak output
        // for the rest of every active agent's lifetime.
        let text = if strict || bytes.capacity() > 64 * 1024 {
            String::from_utf8(std::mem::take(&mut bytes))
                .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        if let Some(sender) = &stdout {
            if !strict {
                log.record_line(direction, text.as_str());
            }
            if sender.send(Ok(text)).await.is_err() {
                stdout = None;
            }
        } else {
            log.record(direction, text);
        }
    }
}

async fn skip_line(reader: &mut (impl AsyncBufRead + Unpin)) -> io::Result<()> {
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            return Ok(());
        }
        let (used, ended) = match buffer.iter().position(|&byte| byte == b'\n') {
            Some(end) => (end + 1, true),
            None => (buffer.len(), false),
        };
        reader.consume(used);
        if ended {
            return Ok(());
        }
    }
}

async fn read_stderr(reader: impl AsyncRead + Unpin, log: Arc<WireLog>, tail: Arc<WireLog>) {
    let (sender, mut lines) = mpsc::channel(32);
    let read = read_lines(
        reader,
        Some(sender),
        log,
        RawDirection::Stderr,
        MAX_STDERR_LINE,
    );
    let collect = async {
        while let Some(Ok(mut line)) = lines.recv().await {
            let mut start = line.len().saturating_sub(2048);
            while !line.is_char_boundary(start) {
                start += 1;
            }
            line.drain(..start);
            tail.record(RawDirection::Stderr, line);
        }
    };
    tokio::join!(read, collect);
}

fn redact_stderr_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    for token in line.split_inclusive(char::is_whitespace) {
        let trimmed = token.trim_end();
        let ws = &token[trimmed.len()..];
        if let Some((prefix, rest)) = trimmed.split_once("://")
            && let Some((_, host_part)) = rest.split_once('@')
        {
            out.push_str(prefix);
            out.push_str("://[redacted]@");
            out.push_str(host_part);
            out.push_str(ws);
            continue;
        }
        if let Some((key, _)) = trimmed.split_once('=') {
            let upper = key.trim_start_matches('-').to_ascii_uppercase();
            if upper.contains("KEY")
                || upper.contains("TOKEN")
                || upper.contains("SECRET")
                || upper.contains("PASSWORD")
            {
                out.push_str(key);
                out.push_str("=[redacted]");
                out.push_str(ws);
                continue;
            }
        }
        if trimmed.starts_with("sk-") && trimmed.len() > 12 {
            out.push_str("sk-[redacted]");
            out.push_str(ws);
            continue;
        }
        out.push_str(token);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "local agent transport timing"]
    async fn perf_session_updates() {
        for (count, size) in [(8192, 24), (16, 1024 * 1024)] {
            let update = if size == 24 {
                json!({"sessionUpdate":"agent_message_chunk","messageId":"turn:answer:0",
                    "content":{"type":"text","text":"x".repeat(size)}})
            } else {
                json!({"sessionUpdate":"tool_call_update","toolCallId":"read",
                    "status":"completed","content":[{"type":"content","content":{"type":"text","text":"x".repeat(size)}}]})
            };
            let line = json!({"jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":"main","update":update}})
            .to_string();
            let data = format!("{line}\n").repeat(count);
            let log = Arc::new(WireLog::default().multiplexed());
            let session = log.session("main");
            let (send, mut receive) = mpsc::channel(128);
            let start = std::time::Instant::now();
            let (_, seen) = tokio::join!(
                read_lines(
                    data.as_bytes(),
                    Some(send),
                    log,
                    RawDirection::Received,
                    MAX_LINE
                ),
                async {
                    let mut seen = 0;
                    while let Some(Ok(line)) = receive.recv().await {
                        std::hint::black_box(
                            serde_json::from_str::<serde_json::Value>(&line).unwrap(),
                        );
                        seen += 1;
                    }
                    seen
                }
            );
            let elapsed = start.elapsed();
            assert_eq!(seen, count);
            assert_eq!(session.snapshot().last().unwrap().text, line);
            eprintln!("transport {count} x {size}: {} us", elapsed.as_micros());
        }
    }

    #[test]
    fn mcp_launch_values_are_opaque_in_logs() {
        let args = vec![
            "app-server".into(),
            "-c".into(),
            "mcp_servers.demo={url='private'}".into(),
            "--mcp-config".into(),
            "private".into(),
            "--verbose".into(),
        ];
        let logged = logged_args(&args);
        assert!(!logged.join(" ").contains("private"));
        assert_eq!(logged.last().unwrap(), "--verbose");
    }

    #[tokio::test]
    async fn large_agent_lines_preserve_framing_and_redaction_boundaries() {
        let first = "大".repeat(40_000);
        let data = format!("{first}\r\nnext\n");
        let log = Arc::new(WireLog::new(128));
        let (send, mut receive) = mpsc::channel(2);
        read_lines(
            data.as_bytes(),
            Some(send),
            log.clone(),
            RawDirection::Received,
            MAX_LINE,
        )
        .await;
        assert_eq!(receive.recv().await.unwrap().unwrap(), first);
        assert_eq!(receive.recv().await.unwrap().unwrap(), "next");
        assert_eq!(log.snapshot().len(), 1);
        assert_eq!(log.snapshot()[0].text, "next");
    }

    #[tokio::test]
    async fn probe_rejects_excess_data_without_waiting_for_newline() {
        let (mut writer, reader) = tokio::io::duplex(8192);
        let (send, mut receive) = mpsc::channel(2);
        tokio::spawn(read_lines(
            reader,
            Some(send),
            Arc::new(WireLog::new(0)),
            RawDirection::Received,
            PROBE_LINE,
        ));
        writer.write_all(&vec![b'x'; PROBE_LINE]).await.unwrap();
        let error = tokio::time::timeout(Duration::from_secs(2), receive.recv())
            .await
            .unwrap()
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn a_stalled_write_fails_and_drops_the_writes_behind_it() {
        let (stdin, _unread) = tokio::io::duplex(16);
        let (writes, queue) = mpsc::channel(4);
        let writer = tokio::spawn(write_lines(
            stdin,
            queue,
            Arc::new(WireLog::default()),
            Duration::from_millis(50),
        ));
        let (done, first) = oneshot::channel();
        writes
            .send(WriteLine {
                text: "x".repeat(64),
                done,
            })
            .await
            .unwrap();
        let (done, second) = oneshot::channel();
        writes
            .send(WriteLine {
                text: "later".into(),
                done,
            })
            .await
            .unwrap();
        assert_eq!(
            first.await.unwrap().unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        assert!(second.await.is_err(), "a queued write must not run later");
        writer.await.unwrap();
    }

    #[tokio::test]
    async fn an_overlong_line_is_cut_and_the_next_line_still_arrives() {
        let (mut agent, output) = tokio::io::duplex(64);
        let (lines, mut received) = mpsc::channel(4);
        let reader = tokio::spawn(read_lines(
            output,
            Some(lines),
            Arc::new(WireLog::default()),
            RawDirection::Received,
            8,
        ));
        agent.write_all(b"0123456789abcdef\nnext\n").await.unwrap();
        drop(agent);
        assert_eq!(received.recv().await.unwrap().unwrap(), "01234567");
        assert_eq!(received.recv().await.unwrap().unwrap(), "next");
        assert!(received.recv().await.is_none());
        reader.await.unwrap();
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;

    #[tokio::test]
    async fn spawns_windows_cmd_wrapper_inside_job_object() {
        let base = std::env::temp_dir().join(format!("arco-cmd-test-{}", std::process::id()));
        let nested = base.join("dir with spaces");
        std::fs::create_dir_all(&nested).unwrap();
        let script = nested.join("agent-shim.cmd");
        std::fs::write(&script, "@echo off\r\necho raw:%*\r\n").unwrap();

        let mut spec = SpawnSpec::new(&script);
        spec.args = vec!["--acp".into(), "a&b".into(), "c|d".into()];
        let (process, mut stdout) = Process::spawn(spec, Arc::new(WireLog::default())).unwrap();
        let line = stdout.recv().await.unwrap().unwrap();
        let status = process.wait().await.unwrap();
        assert_eq!(line.trim(), r#"raw:"--acp" "a&b" "c|d""#);
        assert!(status.success());

        for unsafe_arg in [r#"bad"quote"#, "%COMSPEC%", "!PATH!", "bad\nline"] {
            let mut rejected = SpawnSpec::new(&script);
            rejected.args = vec![unsafe_arg.into()];
            assert!(
                Process::spawn(rejected, Arc::new(WireLog::default())).is_err(),
                "expected {unsafe_arg:?} to be rejected for batch scripts"
            );
        }
        let _ = std::fs::remove_dir_all(&base);
    }
}
