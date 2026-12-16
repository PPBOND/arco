//! Short-lived MCP handshake. Never invoke a tool or follow a redirect.
use super::*;
use arco_agent_api::process::{Process, SpawnSpec, Stdout};
use std::time::Duration;

const VERSION: &str = "2025-06-18";
type Check<T> = Result<T, &'static str>;
#[derive(Debug)]
pub(super) struct Report {
    pub tools: Vec<String>,
    pub tunnel: Option<bool>,
    pub cleanup_failed: bool,
}

enum Transport {
    Local(Process, Stdout),
    Http(reqwest::Client, Option<String>, String),
}

pub(super) fn check(server: &McpServer) -> Check<Report> {
    arco_core::mcp::validate(std::slice::from_ref(server))?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Runtime unavailable")?;
    // Reserve the last second for cleanup, including when negotiation times out.
    let result = rt.block_on(async {
        let end = tokio::time::Instant::now() + Duration::from_secs(12);
        let deadline = end - Duration::from_secs(1);
        let mut transport = tokio::time::timeout_at(deadline, Transport::open(server, deadline))
            .await
            .map_err(|_| "MCP startup timed out")??;
        let result = tokio::time::timeout_at(deadline, transport.list(server))
            .await
            .unwrap_or(Err("MCP timeout"));
        let cleanup = tokio::time::timeout_at(end, transport.close(server))
            .await
            .unwrap_or(false);
        let tools = result?;
        let tunnel = if server
            .args
            .last()
            .is_some_and(|s| s.ends_with("connect.py"))
            && catalog::connector()
                .is_some_and(|c| c.command == server.command && c.args == server.args)
        {
            Some(matches!(
                tokio::time::timeout_at(end, tokio::net::TcpStream::connect("127.0.0.1:18888"))
                    .await,
                Ok(Ok(_))
            ))
        } else {
            None
        };
        Ok(Report {
            tools,
            tunnel,
            cleanup_failed: !cleanup,
        })
    });
    rt.shutdown_background();
    result
}

impl Transport {
    async fn open(server: &McpServer, deadline: tokio::time::Instant) -> Check<Self> {
        if !server.url.is_empty() {
            let client = reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| "HTTP client unavailable")?;
            return Ok(Self::Http(client, None, VERSION.into()));
        }
        let server = server.clone();
        tokio::task::spawn_blocking(move || {
            let cmd = &server.command;
            let path = std::path::Path::new(cmd);
            let program = if path.is_absolute() {
                path.to_owned()
            } else if path.components().count() == 1 {
                arco_agent_api::detection::path_index()
                    .find(&[format!("{cmd}.exe"), format!("{cmd}.cmd"), cmd.clone()])
                    .ok_or("Executable not found on PATH")?
            } else {
                return Err("Use an absolute executable path");
            };
            for key in &server.env_vars {
                if std::env::var_os(key).is_none() {
                    return Err("Missing environment variable");
                }
            }
            let mut spec = SpawnSpec::new(program);
            spec.args = server.args.into_iter().map(Into::into).collect();
            if tokio::time::Instant::now() >= deadline {
                return Err("MCP startup timed out");
            }
            let (process, lines) = Process::spawn_probe(spec).map_err(|e| match e.kind() {
                std::io::ErrorKind::PermissionDenied => "MCP executable access denied",
                std::io::ErrorKind::NotFound => "Executable not found",
                _ => "Cannot start MCP command. Check the executable path.",
            })?;
            Ok(Self::Local(process, lines))
        })
        .await
        .map_err(|_| "MCP startup failed")?
    }

    async fn close(&self, s: &McpServer) -> bool {
        match self {
            Self::Local(process, _) => process.has_exited() || process.kill().await.is_ok(),
            Self::Http(client, Some(id), version) => {
                let Ok(request) = authorize(client.delete(&s.url), s) else {
                    return false;
                };
                request
                    .header("Mcp-Session-Id", id)
                    .header("MCP-Protocol-Version", version)
                    .send()
                    .await
                    .is_ok_and(|r| {
                        r.status().is_success()
                            || r.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED
                    })
            }
            Self::Http(_, None, _) => true,
        }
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

fn authorize(mut req: reqwest::RequestBuilder, s: &McpServer) -> Check<reqwest::RequestBuilder> {
    if !s.bearer_env.is_empty() {
        req = req.bearer_auth(
            std::env::var(&s.bearer_env).map_err(|_| "Missing bearer token variable")?,
        );
    }
    Ok(req)
}

#[cfg(test)]
#[path = "memory_test.rs"]
mod memory_test;

impl Transport {
    async fn list(&mut self, s: &McpServer) -> Check<Vec<String>> {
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
            .ok_or("Unsupported MCP version")?;
        if let Self::Http(_, _, active) = self {
            *active = version.to_owned()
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
            for tool in page["tools"].as_array().ok_or("Invalid tools/list")? {
                if tools.len() >= 512 {
                    return Err("Tool limit exceeded (512)");
                }
                let name = tool["name"]
                    .as_str()
                    .filter(|v| !v.is_empty() && v.len() <= 256 && !v.chars().any(char::is_control))
                    .ok_or("Invalid tool name")?;
                tools.push(name.to_owned());
            }
            let Some(cursor) = page["nextCursor"].as_str().filter(|c| !c.is_empty()) else {
                return Ok(tools);
            };
            params = json!({"cursor":cursor});
        }
        Err("Too many tool pages")
    }

    async fn send(&mut self, s: &McpServer, msg: Value, version: &str) -> Check<Value> {
        let id = &msg["id"];
        let mut reply = match self {
            Self::Local(process, lines) => {
                process
                    .send_line(msg.to_string())
                    .await
                    .map_err(|_| "MCP write failed")?;
                if id.is_null() {
                    return Ok(Value::Null);
                }
                loop {
                    let line = lines
                        .recv()
                        .await
                        .ok_or("MCP process exited")?
                        .map_err(|_| "MCP read failed")?;
                    if line.len() > 2_097_152 {
                        return Err("Response too large");
                    }
                    let v: Value = serde_json::from_str(&line).map_err(|_| "Invalid MCP JSON")?;
                    if let Some(reply) = server_reply(&v) {
                        process
                            .send_line(reply.to_string())
                            .await
                            .map_err(|_| "MCP reply failed")?;
                    } else if v.get("id") == Some(id) {
                        break v;
                    }
                }
            }
            Self::Http(client, session, _) => {
                let mut req = authorize(client.post(&s.url), s)?
                    .header("Accept", "application/json, text/event-stream")
                    .json(&msg);
                if id != 1 {
                    req = req.header("MCP-Protocol-Version", version)
                }
                if let Some(key) = session.as_ref() {
                    req = req.header("Mcp-Session-Id", key)
                }
                let mut res = req.send().await.map_err(|_| "Connection failed")?;
                if !res.status().is_success() {
                    return Err(match res.status().as_u16() {
                        401 | 403 => "HTTP authorization failed",
                        404 => "MCP endpoint not found",
                        _ => "HTTP request rejected",
                    });
                }
                if id == 1 {
                    *session = res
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
                    let Some(chunk) = res.chunk().await.map_err(|_| "Incomplete response")? else {
                        break serde_json::from_slice::<Value>(&data)
                            .map_err(|_| "Invalid MCP response")?;
                    };
                    if data.len() + chunk.len() > 2_097_152 {
                        return Err("Response too large");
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
                                        let mut req = authorize(client.post(&s.url), s)?
                                            .header("Accept", "application/json, text/event-stream")
                                            .header("MCP-Protocol-Version", version);
                                        if let Some(key) = session.as_ref() {
                                            req = req.header("Mcp-Session-Id", key)
                                        }
                                        req.json(&reply)
                                            .send()
                                            .await
                                            .and_then(|r| r.error_for_status())
                                            .map_err(|_| "MCP reply failed")?;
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
            return Err("MCP request failed");
        }
        Ok(reply["result"].take())
    }
}
