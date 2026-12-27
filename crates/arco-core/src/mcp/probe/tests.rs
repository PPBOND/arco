//! One server that answers over HTTP and one that is a program.
use super::*;

#[test]
fn program_variables_share_one_key_snapshot() {
    let dir = tempfile::tempdir().unwrap();
    let file = ServiceKeys::in_folder(dir.path());
    let server = McpServer {
        name: "Docs".into(),
        env_vars: vec!["FIRST".into(), "SECOND".into()],
        ..Default::default()
    };
    let save = |key| {
        file.change(|keys| {
            for name in &server.env_vars {
                keys.set("mcp/docs", name, Some(key))?;
            }
            Ok(())
        })
        .unwrap();
    };
    save("before");
    let read = program_values(dir.path(), &server);
    assert_eq!(read("FIRST").unwrap(), "before");
    save("after");
    assert_eq!(read("SECOND").unwrap(), "before");
    let next = program_values(dir.path(), &server);
    assert_eq!(next("SECOND").unwrap(), "after");
}

#[tokio::test]
async fn mcp_http_lists_paginated_tools_and_closes_session() {
    let tools = paginated_tools(json!({"tools":[{"name":"retain"}]})).await;
    let tools: Vec<_> = tools
        .iter()
        .map(|tool| (&*tool.name, &*tool.detail))
        .collect();
    assert_eq!(tools, [("recall", "Finds memories"), ("retain", "")]);
}

#[tokio::test]
async fn mcp_http_stops_at_the_tool_limit_on_a_page_boundary() {
    let page: Vec<_> = (1..512)
        .map(|i| json!({"name":format!("tool{i}")}))
        .collect();
    let tools = paginated_tools(json!({"tools":page,"nextCursor":"unused"})).await;
    assert_eq!(tools.len(), 512);
    assert_eq!(tools[511].name, "tool511");
}

async fn paginated_tools(second_page: Value) -> Vec<Tool> {
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    let worker = std::thread::spawn(move || {
        let second = json!({"jsonrpc":"2.0","id":3,"result":second_page}).to_string();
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
                    "data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"tools\":[{\"name\":\"recall\",\"description\":\"Finds\\nmemories\"}],\"nextCursor\":\"two\"}}\r\n\r\n",
                ),
                3 => {
                    assert!(body.contains("two"));
                    ("application/json", second.as_str())
                }
                _ => ("application/json", ""),
            };
            write!(stream,"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {kind}\r\nMcp-Session-Id: fixture\r\nContent-Length: {}\r\n\r\n{reply}",reply.len()).unwrap();
        }
    });
    let server = McpServer {
        name: "test".into(),
        url,
        ..Default::default()
    };
    let result = check(&server, Path::new("")).await;
    assert_eq!(result.failure, None);
    assert!(!result.cleanup_failed);
    worker.join().unwrap();
    result.tools
}

#[cfg(windows)]
#[tokio::test]
async fn a_program_lists_its_tools_or_leaves_its_last_words() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mock.ps1");
    std::fs::write(&script,r#"
[Console]::WriteLine("Welcome")
$null=[Console]::ReadLine()
[Console]::WriteLine('{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}}}}')
$null=[Console]::ReadLine()
$null=[Console]::ReadLine()
[Console]::WriteLine('{"jsonrpc":"2.0","id":2,"method":"ping"}')
if (([Console]::ReadLine() | ConvertFrom-Json).id -ne 2) {exit 1}
[Console]::WriteLine('{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"sample"}]}}')
"#).unwrap();
    let mut server = McpServer {
        name: "test".into(),
        command: "powershell".into(),
        args: vec![
            "-NoProfile".into(),
            "-File".into(),
            script.to_string_lossy().into_owned(),
        ],
        ..Default::default()
    };
    let result = check(&server, dir.path()).await;
    assert_eq!(result.tools[0].name, "sample");
    std::fs::write(
        &script,
        "[Console]::Error.WriteLine('no such account')\nexit 3\n",
    )
    .unwrap();
    let failure = check(&server, dir.path()).await.failure.unwrap();
    assert_eq!(failure, Failure::Closed("no such account".into()));
    server.env_vars = vec!["ARCO_TEST_NO_SUCH_KEY".into()];
    let failure = check(&server, dir.path()).await.failure.unwrap();
    assert_eq!(failure, Failure::MissingKey("ARCO_TEST_NO_SUCH_KEY".into()));
    server.env_vars.clear();
    server.command = "arco-no-such-program".into();
    let failure = check(&server, dir.path()).await.failure.unwrap();
    assert_eq!(failure, Failure::NoProgram("arco-no-such-program".into()));
}
