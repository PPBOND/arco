//! One authenticated SSH process carries a bounded, length-prefixed Arco stream.
use super::{absolute, alias, openssh};
use anyhow::{Context, Result, bail};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::mpsc,
};

const PAYLOAD: Option<(&[u8], &str)> = include!(concat!(env!("OUT_DIR"), "/ssh_payload.rs"));
const HOST: &str = "ARCO_SSH_PROJECT_HOST";
const PATH: &str = "ARCO_SSH_PROJECT_PATH";

pub(crate) struct Target {
    pub host: String,
    pub path: String,
}
pub(crate) fn target() -> Option<&'static Target> {
    static CURRENT: std::sync::OnceLock<Option<Target>> = std::sync::OnceLock::new();
    CURRENT
        .get_or_init(|| {
            if !std::env::args_os().any(|arg| arg == "--ssh-project") {
                return None;
            }
            Some(Target {
                host: std::env::var(HOST).unwrap_or_default(),
                path: std::env::var(PATH).unwrap_or_default(),
            })
        })
        .as_ref()
}

pub(super) fn launch(host: &str, path: &str) -> Result<()> {
    use std::os::windows::process::CommandExt;
    if PAYLOAD.is_none() {
        bail!("Missing Linux helper")
    }
    if !alias(host) || !absolute(path) {
        bail!("Invalid target")
    }
    std::process::Command::new(std::env::current_exe()?)
        .args(["--new-instance", "--ssh-project"])
        .env(HOST, host)
        .env(PATH, path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(0x08000000)
        .spawn()?;
    Ok(())
}

// Only build-time hex and byte counts enter the shell. Remote paths travel as data.
fn bootstrap(hash: &str, len: usize) -> String {
    format!(
        r#"set -eu
umask 077
test "$(uname -sm)" = 'Linux x86_64' || exit 65
dir="$HOME/.cache/arco/ssh"
mkdir -p "$dir"
cd "$dir"
bin=./core-{hash}
valid() {{ printf '%s  %s\n' '{hash}' "$1" | sha256sum -c - >/dev/null 2>&1; }}
if ! valid "$bin"; then
 tmp=$(mktemp ./upload.XXXXXXXX)
 trap 'rm -f "$tmp"' EXIT
 printf U
 head -c {len} | gzip -dc > "$tmp"
 valid "$tmp"
 chmod 700 "$tmp"
 mv -f "$tmp" "$bin"
else
 printf C
fi
exec "$bin""#
    )
}

pub(crate) struct Link {
    child: Child,
    input: ChildStdin,
    incoming: mpsc::Receiver<Result<String>>,
}

async fn read(output: &mut ChildStdout) -> Result<String> {
    let n = output.read_u32().await? as usize;
    if n == 0 || n > 64 * 1024 * 1024 {
        bail!("Invalid SSH response size")
    }
    let mut bytes = vec![0; n];
    output.read_exact(&mut bytes).await?;
    Ok(String::from_utf8(bytes)?)
}

impl Link {
    pub async fn connect(target: &Target) -> Result<(Self, String)> {
        tokio::time::timeout(Duration::from_secs(120), Self::start(target, ""))
            .await
            .context("SSH deployment timed out")?
    }

    async fn start(target: &Target, prefix: &str) -> Result<(Self, String)> {
        let (archive, hash) = PAYLOAD.context("Build lacks a Linux helper")?;
        if !alias(&target.host) || !absolute(&target.path) {
            bail!("Invalid SSH project")
        }
        let mut child = Command::new(openssh()?)
            .args([
                "-T",
                "-oBatchMode=yes",
                "-oStrictHostKeyChecking=yes",
                "-oForwardAgent=no",
                "-oClearAllForwardings=yes",
                "-oConnectTimeout=8",
                "-oServerAliveInterval=10",
                "-oServerAliveCountMax=3",
                &target.host,
                &format!("{prefix}{}", bootstrap(hash, archive.len())),
            ])
            .kill_on_drop(true)
            .creation_flags(0x08000000)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = child.stdout.take().unwrap();
        let mut input = child.stdin.take().unwrap();
        match output
            .read_u8()
            .await
            .context("Check SSH access and Linux x86-64 support")?
        {
            b'U' => input.write_all(archive).await?,
            b'C' => {}
            _ => bail!("Unexpected SSH startup output"),
        }
        let (tx, incoming) = mpsc::channel(8);
        let mut link = Self {
            child,
            input,
            incoming,
        };
        link.send(&target.path).await?;
        let session = read(&mut output)
            .await
            .context("Remote core failed to open the project")?;
        // A dedicated reader preserves partially received frames across select cancellation.
        tokio::spawn(async move {
            loop {
                let frame = read(&mut output).await;
                let failed = frame.is_err();
                if tx.send(frame).await.is_err() || failed {
                    break;
                }
            }
        });
        Ok((link, session))
    }

    pub async fn send(&mut self, text: &str) -> Result<()> {
        if text.len() > 32 * 1024 * 1024 {
            bail!("SSH request too large")
        }
        self.input.write_u32(text.len() as u32).await?;
        self.input.write_all(text.as_bytes()).await?;
        Ok(())
    }
    pub async fn next(&mut self) -> Option<Result<String>> {
        self.incoming.recv().await
    }
    pub async fn close(mut self) {
        drop(self.input);
        let _ = tokio::time::timeout(Duration::from_secs(6), self.child.wait()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    async fn rpc(link: &mut Link, id: u64, method: &str, params: Value) -> Result<Value> {
        link.send(&json!({"id":id,"method":method,"params":params}).to_string())
            .await?;
        loop {
            let msg = link.next().await.context("SSH closed")??;
            let v: Value = serde_json::from_str(&msg)?;
            if v["id"] == id {
                if v["error"].is_object() {
                    bail!("{} failed: {}", method, v["error"]["message"])
                }
                return Ok(v["result"].clone());
            }
        }
    }

    #[test]
    fn ssh_destinations_are_not_shell_source() {
        let script = bootstrap(&"a".repeat(64), 123);
        assert!(script.contains("head -c 123"));
        assert!(!alias("-oProxyCommand"));
        assert!(!alias("x;echo"));
        assert!(!absolute("/../etc"));
    }

    #[tokio::test]
    #[ignore = "Requires a disposable remote directory with home and project space/demo.txt"]
    async fn isolated_helper_roundtrip() -> Result<()> {
        let tmp = std::env::var("ARCO_TEST_REMOTE")?;
        let suffix = tmp
            .strip_prefix("/tmp/arco-link.")
            .context("fixture path")?;
        assert!(suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_alphanumeric()));
        let target = Target {
            host: std::env::var("ARCO_TEST_HOST")?,
            path: format!("{tmp}/project space"),
        };
        let prefix =
            format!("export HOME={tmp}/home;unset CODEX_HOME CLAUDE_CONFIG_DIR ARCO_HOME; ");
        tokio::time::timeout(Duration::from_secs(125), async {
            for _ in 0..2 {
                let start = std::time::Instant::now();
                let (mut link, session) = Link::start(&target, &prefix).await?;
                rpc(
                    &mut link,
                    1,
                    "app.hello",
                    json!({"session":session,"protocolVersion":1,"clientName":"Arco SSH"}),
                )
                .await?;
                let projects = rpc(&mut link, 2, "projects.list", json!({})).await?;
                assert!(projects.to_string().contains(&target.path));
                println!("startup {:?}", start.elapsed());
                let cwd = &target.path;
                for (i, method) in [
                    "workspace.listFiles",
                    "workspace.readFile",
                    "workspace.gitStatus",
                ]
                .iter()
                .enumerate()
                {
                    let t = std::time::Instant::now();
                    let mut params = json!({"cwd":cwd});
                    if i < 2 {
                        params["path"] = json!(if i == 0 { "" } else { "demo.txt" });
                    }
                    let data = rpc(&mut link, i as u64 + 3, method, params).await?;
                    assert!(
                        data.to_string()
                            .contains(if i == 1 { "hello" } else { "demo.txt" }),
                        "{method}"
                    );
                    println!("{method} {:?}", t.elapsed());
                }
                link.close().await;
            }
            Ok(())
        })
        .await?
    }
}
