use super::{BrowserKind, Call, DISCONNECTED, Problem, START, Shared, cdp};
use arco_agent_api::process::{Process, SpawnSpec};
use notify::{RecursiveMode, Watcher};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::Read,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot};
use windows::Win32::UI::Shell::{
    CSIDL_LOCAL_APPDATA, CSIDL_PROGRAM_FILES, CSIDL_PROGRAM_FILESX86, SHGetFolderPathW,
};

fn executable(kind: BrowserKind) -> Option<PathBuf> {
    let relative = match kind {
        BrowserKind::Chrome => r"Google\Chrome\Application\chrome.exe",
        BrowserKind::Edge => r"Microsoft\Edge\Application\msedge.exe",
    };
    [
        CSIDL_PROGRAM_FILES,
        CSIDL_PROGRAM_FILESX86,
        CSIDL_LOCAL_APPDATA,
    ]
    .into_iter()
    .filter_map(|id| {
        let mut path = [0; 260];
        // SAFETY: SHGetFolderPathW receives its required MAX_PATH buffer.
        unsafe { SHGetFolderPathW(None, id as i32, None, 0, &mut path) }.ok()?;
        let end = path.iter().position(|&c| c == 0)?;
        let base = PathBuf::from(OsString::from_wide(&path[..end]));
        base.is_absolute().then(|| base.join(relative))
    })
    .find(|path| path.is_file())
}

fn spec(program: PathBuf, profile: &Path) -> SpawnSpec {
    let mut spec = SpawnSpec::new(program);
    spec.cwd = Some(profile.to_owned());
    let mut data = OsString::from("--user-data-dir=");
    data.push(profile);
    spec.args.push(data);
    spec.args.extend(
        [
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-mode",
            "--disable-background-networking",
            "--disable-extensions",
            "--disable-sync",
            "--remote-debugging-address=127.0.0.1",
            "--remote-debugging-port=0",
            "--no-startup-window",
        ]
        .map(OsString::from),
    );
    spec
}

pub(super) fn endpoint(text: &str) -> Option<(u16, &str)> {
    let mut parts = text.lines();
    let port = parts.next()?.parse::<u16>().ok()?;
    let path = parts.next()?;
    let id = path.strip_prefix("/devtools/browser/")?;
    (port != 0 && parts.next().is_none() && id.len() == 36 && uuid::Uuid::parse_str(id).is_ok())
        .then_some((port, path))
}

async fn connect(profile: &Path, mut events: mpsc::Receiver<()>) -> Result<cdp::Socket, Problem> {
    use tokio::net::TcpStream;
    use tokio_tungstenite::{client_async_with_config, tungstenite::protocol::WebSocketConfig};
    let file = profile.join("DevToolsActivePort");
    let mut text = String::with_capacity(96);
    loop {
        if fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file() && meta.len() <= 128)
            && let Ok(port_file) = File::open(&file)
        {
            text.clear();
            if port_file.take(129).read_to_string(&mut text).is_ok()
                && let Some((port, path)) = endpoint(&text)
            {
                // Only a direct connection to the endpoint in our fresh profile. No redirects.
                let tcp = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                    .await
                    .map_err(|_| START)?;
                let _ = tcp.set_nodelay(true);
                let config = WebSocketConfig::default()
                    .read_buffer_size(8192)
                    .write_buffer_size(0)
                    .max_write_buffer_size(1024 * 1024)
                    .max_frame_size(Some(512 * 1024))
                    .max_message_size(Some(512 * 1024));
                return client_async_with_config(
                    format!("ws://127.0.0.1:{port}{path}"),
                    tcp,
                    Some(config),
                )
                .await
                .map(|(socket, _)| socket)
                .map_err(|_| START);
            }
        }
        events.recv().await.ok_or(START)?;
    }
}

async fn supervise(
    kind: BrowserKind,
    url: &str,
    profile: &Path,
    state: &Shared,
    queue: mpsc::Receiver<Call>,
    mut cancelled: oneshot::Receiver<()>,
) -> Result<(), Problem> {
    let program =
        executable(kind).ok_or(("未找到所选浏览器", "The selected browser is not installed"))?;
    let (tx, events) = mpsc::channel(1);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| {
            event
                .paths
                .iter()
                .any(|p| p.file_name() == Some(OsStr::new("DevToolsActivePort")))
        }) {
            let _ = tx.try_send(());
        }
    })
    .map_err(|_| START)?;
    watcher
        .watch(profile, RecursiveMode::NonRecursive)
        .map_err(|_| START)?;
    if !matches!(
        cancelled.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ) {
        return Ok(());
    }
    // This API assigns a kill-on-close Windows job before the first browser thread runs.
    let (process, _) = Process::spawn_probe(spec(program, profile)).map_err(|_| START)?;
    let session = async {
        let open = async {
            let socket = connect(profile, events).await?;
            drop(watcher);
            cdp::Session::open(socket, state).await
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let session = tokio::time::timeout_at(deadline, open)
            .await
            .map_err(|_| START)??;
        session.serve(url, deadline, queue).await;
        Ok(())
    };
    let result = tokio::select! {
        biased;
        _ = &mut cancelled => Ok(()),
        _ = process.wait() => Err(DISCONNECTED),
        result = session => result,
    };
    if let Err(problem) = result {
        state.revoke(Some(problem));
    }
    if !process.has_exited()
        && !matches!(
            tokio::time::timeout(Duration::from_secs(3), process.kill()).await,
            Ok(Ok(_))
        )
        && !process.has_exited()
    {
        return Err(DISCONNECTED);
    }
    Ok(())
}

pub(super) fn run(
    kind: BrowserKind,
    url: &str,
    state: &Shared,
    queue: mpsc::Receiver<Call>,
    cancelled: oneshot::Receiver<()>,
) -> Result<(), Problem> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(3)
        .build()
        .map_err(|_| START)?;
    let profile = tempfile::TempDir::with_prefix("arco-browser-").map_err(|_| START)?;
    let result = runtime.block_on(supervise(
        kind,
        url,
        profile.path(),
        state,
        queue,
        cancelled,
    ));
    drop(runtime);
    remove_profile(profile)?;
    result
}

pub(super) fn remove_profile(profile: tempfile::TempDir) -> Result<(), Problem> {
    // Descendants and virus scanners can briefly hold files after the job terminates.
    let path = profile.path().to_owned();
    if profile.close().is_ok() {
        return Ok(());
    }
    for delay in [10, 30, 90, 270, 810] {
        std::thread::sleep(Duration::from_millis(delay));
        if fs::remove_dir_all(&path).is_ok() || !path.try_exists().unwrap_or(true) {
            return Ok(());
        }
    }
    Err((
        "无法清理浏览器临时目录",
        "Could not remove the temporary browser profile",
    ))
}
