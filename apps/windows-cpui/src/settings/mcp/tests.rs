use super::*;

#[test]
fn native_names_do_not_export_agent_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(
        &path,
        "[mcp_servers.local]\ncommand='unused'\n[mcp_servers.local.env]\nKEY='private'\n",
    )
    .unwrap();
    assert_eq!(
        arco_core::mcp::native_names(&path, false).unwrap(),
        ["local"]
    );
    std::fs::write(
        &path,
        r#"{"mcpServers":{"remote":{"url":"https://example.test"}}}"#,
    )
    .unwrap();
    assert_eq!(
        arco_core::mcp::native_names(&path, true).unwrap(),
        ["remote"]
    );
}

#[test]
fn mcp_agent_arguments_are_safe() {
    let mut s = McpServer {
        name: "hindsight".into(),
        url: "http://127.0.0.1:8888/mcp".into(),
        enabled: true,
        ..Default::default()
    };
    assert!(arco_core::mcp::validate(&[s.clone()]).is_ok());
    for bad in [
        "http://example.org",
        "https://example.org/?token=value",
        "https://name:pw@example.org/",
    ] {
        s.url = bad.into();
        assert!(arco_core::mcp::validate(&[s.clone()]).is_err())
    }
}

#[test]
fn mcp_http_lists_paginated_tools_and_closes_session() {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        for n in 0..5 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut len = 0;
            let mut session = false;
            let mut version = false;
            for line in reader.by_ref().lines() {
                let line = line.unwrap().to_lowercase();
                if line.is_empty() {
                    break;
                }
                if let Some(value) = line.strip_prefix("content-length: ") {
                    len = value.parse().unwrap()
                }
                if line == "mcp-protocol-version: 2025-06-18" {
                    version = true
                }
                if line == "mcp-session-id: fixture" {
                    session = true
                }
                if n == 4 && line.contains("http/1.1") {
                    assert!(line.starts_with("delete "))
                }
            }
            assert_eq!(session, n != 0);
            assert_eq!(version, n != 0);
            let mut data = vec![0; len];
            reader.read_exact(&mut data).unwrap();
            let body = String::from_utf8(data).unwrap();
            assert!(!body.contains("tools/call"));
            let (kind, reply) = match n {
                0 => (
                    "application/json",
                    r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}"#,
                ),
                2 => (
                    "text/event-stream",
                    "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"recall\"}],\"nextCursor\":\"two\"}}\r\n\r\n",
                ),
                3 => {
                    assert!(body.contains("two"));
                    (
                        "application/json",
                        r#"{"jsonrpc":"2.0","id":3,"result":{"tools":[{"name":"retain"}]}}"#,
                    )
                }
                _ => ("application/json", ""),
            };
            write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {kind}\r\nMcp-Session-Id: fixture\r\nContent-Length: {}\r\n\r\n{reply}",reply.len()).unwrap();
        }
    });
    let result = probe::check(&McpServer {
        name: "test".into(),
        url,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(result.tools, ["recall", "retain"]);
    assert!(!result.cleanup_failed);
    worker.join().unwrap();
}

#[test]
fn mcp_stdio_lists_tools() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mock.ps1");
    std::fs::write(&script,r#"
$null=[Console]::ReadLine()
[Console]::WriteLine('{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}')
$null=[Console]::ReadLine()
$null=[Console]::ReadLine()
[Console]::WriteLine('{"jsonrpc":"2.0","id":2,"method":"ping"}')
if (([Console]::ReadLine() | ConvertFrom-Json).id -ne 2) {exit 1}
[Console]::WriteLine('{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"sample"}]}}')
"#).unwrap();
    let result = probe::check(&McpServer {
        name: "test".into(),
        command: "powershell".into(),
        args: vec![
            "-NoProfile".into(),
            "-File".into(),
            script.to_string_lossy().into_owned(),
        ],
        ..Default::default()
    })
    .unwrap();
    assert_eq!(result.tools, ["sample"]);
}

#[test]
fn profile_change_drops_stale_scan() {
    let (tx, rx) = mpsc::sync_channel(1);
    tx.send(Ok(Native {
        names: vec!["old".into()],
        labels: "old".into(),
    }))
    .unwrap();
    let mut state = Center {
        path: "new".into(),
        running: Some(Job::Scan("old".into(), rx)),
        ..Default::default()
    };
    state.poll();
    assert!(state.native.is_none());
    assert!(state.running.is_none());
}

#[test]
#[ignore = "offscreen MCP settings benchmark"]
fn mcp_frame_cost() {
    use cpui::{App, Context, Offscreen, Theme};
    struct Page(Conversation);
    impl App for Page {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.render(ui)
        }
    }
    let mut app = crate::settings::gallery_tests::app("zh", false, 1.);
    let servers: Vec<McpServer> = (0..32)
        .map(|i| McpServer {
            name: format!("demo-{i}"),
            command: "fixture".into(),
            ..Default::default()
        })
        .collect();
    app.product.settings = json!({"agents":{"codex":{"enabled":true,"mcpServers":servers}}});
    app.product.settings_page = Some("mcp".into());
    let fonts = crate::assets::fonts(&app.product.prefs);
    let mut target = Offscreen::with_fonts(1152., 780., 1.25, &fonts).unwrap();
    let mut context = Context::new(Theme {
        motion: 0.,
        ..Theme::light()
    });
    let mut page = Page(app);
    for _ in 0..8 {
        context.frame(&mut target, &mut page);
    }
    for scenario in ["installed", "tools", "market"] {
        let center = page.0.product.mcp.as_mut().unwrap();
        assert_eq!(center.servers.len(), 32);
        if scenario == "tools" {
            center.checked = Some((
                servers[0].clone(),
                Ok(Summary {
                    count: 512,
                    names: (0..512)
                        .map(|n| format!("tool-{n}"))
                        .collect::<Vec<_>>()
                        .join(" · "),
                    tunnel: None,
                    cleanup_failed: false,
                }),
            ));
        }
        if scenario == "market" {
            center.market.fixture();
            center.browsing = true;
        }
        for _ in 0..8 {
            context.frame(&mut target, &mut page);
        }
        let before = page.0.product.next;
        let mut times = Vec::new();
        for _ in 0..100 {
            let start = std::time::Instant::now();
            context.frame(&mut target, &mut page);
            times.push(start.elapsed().as_micros());
        }
        times.sort_unstable();
        assert_eq!(before, page.0.product.next);
        println!(
            "MCP {scenario} n=100 p50_us={} p95_us={} rpc=0",
            times[49], times[94]
        );
    }
}
