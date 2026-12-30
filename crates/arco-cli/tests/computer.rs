use std::process::Command;

#[test]
fn computer_use_relay_refuses_non_local_or_unauthenticated_servers() {
    let dir = tempfile::tempdir().unwrap();
    for url in [
        "http://example.com/api/computer-tools",
        "http://127.0.0.1:1/api/computer-tools",
    ] {
        let status = Command::new(env!("CARGO_BIN_EXE_arco"))
            .args(["--computer-mcp", url])
            .env_remove("ARCO_COMPUTER_TOKEN")
            .env("ARCO_HOME", dir.path())
            .env("HOME", dir.path())
            .env("USERPROFILE", dir.path())
            .env("CODEX_HOME", dir.path())
            .status()
            .unwrap();
        assert!(!status.success());
    }
}

#[test]
fn computer_relay_cancels_a_pending_call_on_eof() {
    use serde_json::{Value, json};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        process::Stdio,
        time::{Duration, Instant},
    };

    let dir = tempfile::tempdir().unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    server.set_nonblocking(true).unwrap();
    let url = format!("http://{}/api/computer-tools", server.local_addr().unwrap());
    let mut relay = Command::new(env!("CARGO_BIN_EXE_arco"))
        .args(["--computer-mcp", &url])
        .env("ARCO_COMPUTER_TOKEN", "relay-fixture")
        .env("ARCO_HOME", dir.path())
        .env("HOME", dir.path())
        .env("USERPROFILE", dir.path())
        .env("CODEX_HOME", dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let request = || {
        let deadline = Instant::now() + Duration::from_secs(5);
        let stream = loop {
            if let Ok((stream, _)) = server.accept() {
                break stream;
            }
            assert!(Instant::now() < deadline, "relay did not connect");
            std::thread::sleep(Duration::from_millis(5));
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut input = BufReader::new(stream);
        let headers = input
            .by_ref()
            .lines()
            .map(Result::unwrap)
            .take_while(|line| !line.is_empty())
            .collect::<Vec<_>>();
        assert_eq!(headers[0], "POST /api/computer-tools HTTP/1.1");
        assert!(
            headers
                .iter()
                .any(|line| line.eq_ignore_ascii_case("authorization: Bearer relay-fixture"))
        );
        let size = headers
            .iter()
            .find_map(|line| {
                line.to_lowercase()
                    .strip_prefix("content-length: ")
                    .and_then(|n| n.parse().ok())
            })
            .unwrap();
        let mut body = vec![0; size];
        input.read_exact(&mut body).unwrap();
        (
            input.into_inner(),
            serde_json::from_slice::<Value>(&body).unwrap(),
        )
    };
    let mut stdin = relay.stdin.take().unwrap();
    let call = json!({"jsonrpc":"2.0","id":"in-flight","method":"tools/call","params":{"name":"desktop_observe"}});
    writeln!(stdin, "{call}").unwrap();
    let (_held, sent) = request();
    assert_eq!(sent, call);
    drop(stdin);
    let (mut stream, cancelled) = request();
    assert_eq!(cancelled["method"], "notifications/cancelled");
    assert_eq!(cancelled["params"]["requestId"], "in-flight");
    stream
        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
        .unwrap();
    assert!(relay.wait().unwrap().success());
}
