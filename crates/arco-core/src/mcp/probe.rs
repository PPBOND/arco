//! Connects to a server once and lists its tools. Never calls one and never follows a redirect.
use super::*;
use crate::service_keys::ServiceKeys;
use arco_agent_api::process::{Process, SpawnSpec, Stdout};
use arco_proto::rpc::{McpCheckResult, McpFailure as Failure, McpTool as Tool};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

const VERSION: &str = "2025-06-18";
/// How long a service may take to answer.
const REMOTE: Duration = Duration::from_secs(12);
/// A program can have to be downloaded before it starts for the first time.
const LOCAL: Duration = Duration::from_secs(90);
type Check<T> = Result<T, Failure>;

/// The value of a variable: the key the user gave to Arco, or the system's.
fn value(name: &str, stored: Option<String>) -> Check<std::ffi::OsString> {
    stored
        .map(Into::into)
        .or_else(|| std::env::var_os(name))
        .ok_or_else(|| Failure::MissingKey(name.into()))
}

/// A concurrent key update must not mix two versions in one program's environment.
fn program_values(data: &Path, server: &McpServer) -> impl Fn(&str) -> Check<std::ffi::OsString> {
    let stored = (!data.as_os_str().is_empty() && !server.env_vars.is_empty()).then(|| {
        let keys = ServiceKeys::in_folder(data).read().unwrap_or_default();
        (keys, owner(&server.name))
    });
    move |name| {
        let key = stored
            .as_ref()
            .and_then(|(keys, owner)| keys.get(owner, name));
        value(name, key)
    }
}

/// The program that a command starts, found as the agents find it.
pub(super) fn locate(command: &str) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return path.is_file().then(|| path.to_owned());
    }
    if path.components().count() != 1 {
        return None;
    }
    let names = [
        format!("{command}.exe"),
        format!("{command}.cmd"),
        command.to_owned(),
    ];
    arco_agent_api::detection::path_index().find(&names)
}

enum Transport {
    Local(Process, Stdout),
    Http(Service),
}

struct Service {
    client: reqwest::Client,
    token: Option<String>,
    session: Option<String>,
    version: String,
}

/// `data` is Arco's own folder, which has the keys. It is empty for a server that has none there.
pub(crate) async fn check(server: &McpServer, data: &Path) -> McpCheckResult {
    let result = attempt(server, data).await;
    result.unwrap_or_else(|failure| McpCheckResult {
        failure: Some(failure),
        ..McpCheckResult::default()
    })
}

async fn attempt(server: &McpServer, data: &Path) -> Check<McpCheckResult> {
    validate(std::slice::from_ref(server)).map_err(Failure::Invalid)?;
    let patience = if server.url.is_empty() { LOCAL } else { REMOTE };
    // Reserve the last second for cleanup, including when negotiation times out.
    let end = tokio::time::Instant::now() + patience;
    let deadline = end - Duration::from_secs(1);
    let opened = Transport::open(server, data, deadline);
    let mut transport = tokio::time::timeout_at(deadline, opened)
        .await
        .map_err(|_| Failure::Timeout)??;
    let result = tokio::time::timeout_at(deadline, transport.list(server))
        .await
        .unwrap_or(Err(Failure::Timeout));
    let cleanup = tokio::time::timeout_at(end, transport.close(server))
        .await
        .unwrap_or(false);
    let tools = result?;
    let tunnel = if host::is_connector(server) {
        let open = tokio::net::TcpStream::connect("127.0.0.1:18888");
        Some(matches!(
            tokio::time::timeout_at(end, open).await,
            Ok(Ok(_))
        ))
    } else {
        None
    };
    Ok(McpCheckResult {
        tools,
        tunnel,
        cleanup_failed: !cleanup,
        failure: None,
    })
}

impl Transport {
    async fn open(server: &McpServer, data: &Path, deadline: tokio::time::Instant) -> Check<Self> {
        if !server.url.is_empty() {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| Failure::Unreachable)?;
            let name = Some(&server.bearer_env).filter(|name| !name.is_empty());
            let token = name
                .map(|name| value(name, stored_key(data, &server.name, name)))
                .transpose()?;
            return Ok(Self::Http(Service {
                client,
                token: token.map(|token| token.to_string_lossy().into_owned()),
                session: None,
                version: VERSION.into(),
            }));
        }
        let (server, data) = (server.clone(), data.to_owned());
        tokio::task::spawn_blocking(move || {
            let missing = || Failure::NoProgram(server.command.clone());
            let mut spec = SpawnSpec::new(locate(&server.command).ok_or_else(missing)?);
            let read = program_values(&data, &server);
            for name in &server.env_vars {
                spec.env.insert(name.into(), read(name)?);
            }
            spec.args = server.args.iter().map(Into::into).collect();
            if tokio::time::Instant::now() >= deadline {
                return Err(Failure::Timeout);
            }
            let (process, lines) = Process::spawn_probe(spec).map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => missing(),
                _ => Failure::NotAllowed,
            })?;
            Ok(Self::Local(process, lines))
        })
        .await
        .map_err(|_| Failure::NotAllowed)?
    }

    async fn close(&self, s: &McpServer) -> bool {
        match self {
            Self::Local(process, _) => process.has_exited() || process.kill().await.is_ok(),
            Self::Http(service) if service.session.is_some() => service
                .request(service.client.delete(&s.url))
                .header("MCP-Protocol-Version", &service.version)
                .send()
                .await
                .is_ok_and(|r| {
                    r.status().is_success() || r.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED
                }),
            Self::Http(_) => true,
        }
    }
}

impl Service {
    fn request(&self, mut request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(session) = &self.session {
            request = request.header("Mcp-Session-Id", session);
        }
        request
    }
}

#[test]
fn distinguish_requests_from_responses() {
    let ping = server_reply(&json!({"method":"ping","id":2})).unwrap();
    assert_eq!(ping["result"], json!({}));
    assert_eq!(
        server_reply(&json!({"method":"unknown","id":"a"})).unwrap()["error"]["code"],
        -32601
    );
    assert!(server_reply(&json!({"method":"notifications/message"})).is_none());
    assert!(server_reply(&ping).is_none());
}

fn server_reply(v: &Value) -> Option<Value> {
    let method = v.get("method")?.as_str()?;
    let id = v.get("id")?;
    if id.is_null() {
        return None;
    }
    Some(if method == "ping" {
        json!({"jsonrpc":"2.0","id":id,"result":{}})
    } else {
        json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}})
    })
}

const LARGEST: usize = 2_097_152;

/// Why a program is gone, in its own words.
async fn last_words(process: &Process) -> Failure {
    let text = process.stderr_text().await;
    let last = text.lines().rfind(|line| !line.trim().is_empty());
    Failure::Closed(last.unwrap_or_default().trim().chars().take(300).collect())
}

#[cfg(test)]
#[path = "probe/memory.rs"]
mod memory;
#[cfg(test)]
#[path = "probe/tests.rs"]
mod tests;

impl Transport {
    async fn list(&mut self, s: &McpServer) -> Check<Vec<Tool>> {
        let request = json!({
            "jsonrpc":"2.0", "id":1, "method":"initialize",
            "params":{
                "protocolVersion":VERSION, "capabilities":{},
                "clientInfo":{"name":"Arco","version":env!("CARGO_PKG_VERSION")}
            }
        });
        let init = self.send(s, request, VERSION).await?;
        let version = init["protocolVersion"]
            .as_str()
            .filter(|v| {
                matches!(
                    *v,
                    "2024-11-05" | "2025-03-26" | "2025-06-18" | "2025-11-25"
                )
            })
            .ok_or(Failure::Protocol)?;
        if let Self::Http(service) = self {
            version.clone_into(&mut service.version);
        }
        self.send(
            s,
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            version,
        )
        .await?;
        let mut tools = Vec::new();
        let mut params = json!({});
        for id in 2..18 {
            let page = self
                .send(
                    s,
                    json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params}),
                    version,
                )
                .await?;
            for tool in page["tools"].as_array().ok_or(Failure::Protocol)? {
                let name = tool["name"]
                    .as_str()
                    .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
                    .ok_or(Failure::Protocol)?;
                let title = tool["title"].as_str().filter(|title| *title != name);
                let detail = tool["description"].as_str().or(title).unwrap_or_default();
                // One line is shown, so the rest of a long description is not kept.
                let words = detail.split_whitespace().take(60).collect::<Vec<_>>();
                tools.push(Tool {
                    name: name.to_owned(),
                    detail: words.join(" ").chars().take(300).collect(),
                });
                if tools.len() == 512 {
                    return Ok(tools);
                }
            }
            let Some(cursor) = page["nextCursor"].as_str().filter(|c| !c.is_empty()) else {
                return Ok(tools);
            };
            params = json!({"cursor":cursor});
        }
        Ok(tools)
    }

    async fn send(&mut self, s: &McpServer, msg: Value, version: &str) -> Check<Value> {
        let id = &msg["id"];
        let mut reply = match self {
            Self::Local(process, lines) => {
                if process.send_line(msg.to_string()).await.is_err() {
                    return Err(last_words(process).await);
                }
                if id.is_null() {
                    return Ok(Value::Null);
                }
                loop {
                    let Some(line) = lines.recv().await else {
                        return Err(last_words(process).await);
                    };
                    let line = line.map_err(|_| Failure::Protocol)?;
                    if line.len() > LARGEST {
                        return Err(Failure::Protocol);
                    }
                    // Some programs also print a greeting there.
                    let Ok(v) = serde_json::from_str::<Value>(&line) else {
                        continue;
                    };
                    if let Some(reply) = server_reply(&v) {
                        if process.send_line(reply.to_string()).await.is_err() {
                            return Err(last_words(process).await);
                        }
                    } else if v.get("id") == Some(id) {
                        break v;
                    }
                }
            }
            Self::Http(service) => {
                let mut req = service
                    .request(service.client.post(&s.url))
                    .header("Accept", "application/json, text/event-stream")
                    .json(&msg);
                if id != 1 {
                    req = req.header("MCP-Protocol-Version", version)
                }
                let mut res = req.send().await.map_err(|_| Failure::Unreachable)?;
                if !res.status().is_success() {
                    return Err(match res.status().as_u16() {
                        401 | 403 => Failure::Unauthorized,
                        404 | 405 | 410 => Failure::NotFound,
                        500.. => Failure::Unreachable,
                        _ => Failure::Protocol,
                    });
                }
                if id == 1 {
                    service.session = res
                        .headers()
                        .get("Mcp-Session-Id")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned)
                }
                if id.is_null() {
                    return Ok(Value::Null);
                }
                let sse = res
                    .headers()
                    .get("content-type")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.starts_with("text/event-stream"));
                let mut data = Vec::new();
                let mut start = 0;
                let mut event = Vec::new();
                'body: loop {
                    let Some(chunk) = res.chunk().await.map_err(|_| Failure::Unreachable)? else {
                        break serde_json::from_slice::<Value>(&data)
                            .map_err(|_| Failure::Protocol)?;
                    };
                    if data.len() + chunk.len() > LARGEST {
                        return Err(Failure::Protocol);
                    }
                    let old = data.len();
                    data.extend_from_slice(&chunk);
                    if sse {
                        for i in old..data.len() {
                            if data[i] != b'\n' {
                                continue;
                            }
                            let line = data[start..i]
                                .strip_suffix(b"\r")
                                .unwrap_or(&data[start..i]);
                            start = i + 1;
                            if let Some(part) = line.strip_prefix(b"data:") {
                                event.extend_from_slice(part);
                                event.push(b'\n');
                            } else if line.is_empty() {
                                if let Ok(v) = serde_json::from_slice::<Value>(&event) {
                                    if let Some(reply) = server_reply(&v) {
                                        service
                                            .request(service.client.post(&s.url))
                                            .header("Accept", "application/json, text/event-stream")
                                            .header("MCP-Protocol-Version", version)
                                            .json(&reply)
                                            .send()
                                            .await
                                            .and_then(|r| r.error_for_status())
                                            .map_err(|_| Failure::Unreachable)?;
                                    } else if v.get("id") == Some(id) {
                                        break 'body v;
                                    }
                                }
                                event.clear();
                            }
                        }
                    }
                }
            }
        };
        if reply.get("id") != Some(id) || reply["jsonrpc"] != "2.0" || !reply["result"].is_object()
        {
            return Err(Failure::Protocol);
        }
        Ok(reply["result"].take())
    }
}
