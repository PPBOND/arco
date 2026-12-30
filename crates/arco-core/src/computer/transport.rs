//! Only ACP clients without HTTP MCP need this stdio relay. It never runs the
//! driver or reads desktop settings. The host authenticates every request.
use super::*;
use arco_agent_api::children::ToolServer;
use std::io::{BufRead, Read, Write};

pub fn entry() -> Result<bool> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--computer-mcp")) {
        return Ok(false);
    }
    let url = args
        .next()
        .context("Missing local endpoint")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("Invalid endpoint"))?;
    let addr = url
        .strip_prefix("http://")
        .and_then(|s| s.strip_suffix(PATH))
        .and_then(|s| s.parse::<std::net::SocketAddr>().ok())
        .context("Invalid address")?;
    ensure!(
        args.next().is_none() && addr.ip().is_loopback(),
        "Local endpoints only"
    );
    let token = std::env::var(ToolServer::COMPUTER_TOKEN)?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(relay(url, token))?;
    Ok(true)
}

async fn relay(url: String, token: String) -> Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(115))
        .build()?;
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        loop {
            let mut line = String::new();
            if !matches!(input.by_ref().take(256*1024).read_line(&mut line),Ok(n) if n>0 && n<256*1024)
            {
                break;
            }
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && tx.blocking_send(message).is_err()
            {
                break;
            }
        }
    });
    'messages: while let Some(mut message) = rx.recv().await {
        if message["method"] == "initialize" {
            message["arcoRelayPid"] = json!(std::process::id());
        }
        let Some(id) = message.get("id").filter(|id| !id.is_null()) else {
            continue;
        };
        let request = async {
            let response = client
                .post(&url)
                .bearer_auth(&token)
                .json(&message)
                .send()
                .await?
                .error_for_status()?;
            response.bytes().await
        };
        tokio::pin!(request);
        loop {
            tokio::select! {
                answer=&mut request=>{
                    let bytes=answer?;
                    output(&bytes)?;
                    break;
                }
                incoming=rx.recv()=>{
                    let Some(other)=incoming else {
                        // Closing stdin while an approval is open is a cancellation too.
                        if message["method"] == "tools/call" {
                            let cancel=json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":id}});
                            let _=client.post(&url).bearer_auth(&token).json(&cancel)
                                .timeout(Duration::from_secs(2)).send().await;
                        }
                        return Ok(());
                    };
                    if other["method"]=="notifications/cancelled" && other["params"]["requestId"]==*id{
                        // Tell the host which operation was cancelled, then keep the relay alive.
                        let _=client.post(&url).bearer_auth(&token).json(&other)
                            .timeout(Duration::from_secs(2)).send().await;
                        continue 'messages;
                    }
                    if let Some(other_id)=other.get("id"){
                        let mut reply=json!({"jsonrpc":"2.0","id":other_id});
                        match other["method"].as_str() {
                            Some("ping") => reply["result"]=json!({}),
                            Some("tools/call") if other["params"]["name"]=="session_stop"=>{
                                let bytes=client.post(&url).bearer_auth(&token).json(&other).timeout(Duration::from_secs(3))
                                    .send().await?.error_for_status()?.bytes().await?;
                                output(&bytes)?;
                                continue;
                            }
                            Some("tools/call") => reply["result"]=error("Computer Use is busy"),
                            _ => reply["error"]=json!({"code":-32000,"message":"Computer Use is busy"}),
                        }
                        output(&serde_json::to_vec(&reply)?)?;
                    }
                }
            }
        }
    }
    Ok(())
}

fn output(bytes: &[u8]) -> Result<()> {
    let mut out = std::io::stdout().lock();
    out.write_all(bytes)?;
    writeln!(out)?;
    out.flush()?;
    Ok(())
}
