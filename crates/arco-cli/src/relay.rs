//! The operator's terminal talks to the same authenticated local RPC as CPUI.
use super::Result;
use arco_core::server::{DesktopConnection, DesktopConnector};
use serde_json::{Value, json};
use std::io::{self, IsTerminal};
use tokio::{sync::mpsc, task::JoinHandle};

pub fn start(connector: DesktopConnector) -> Result<JoinHandle<()>> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("Relay management requires an interactive local terminal".into());
    }
    let (tx, mut rx) = mpsc::channel(1);
    // A blocking stdin read cannot be cancelled by Tokio on process shutdown.
    std::thread::Builder::new()
        .name("relay-console".into())
        .spawn(move || {
            for line in io::stdin().lines().map_while(io::Result::ok) {
                if tx.blocking_send(line).is_err() {
                    break;
                }
            }
        })?;
    Ok(tokio::spawn(async move {
        let mut client = connector.connect();
        let params = json!({"clientName":"arco-console","protocolVersion":arco_proto::PROTOCOL_VERSION,"session":client.session()});
        if call(&mut client, 0, "app.hello", params).await.is_err() {
            eprintln!("Local relay management failed to authenticate");
            return;
        }
        println!(
            "Commands: configure FILE, start PROFILE, invite PROFILE, status, approve ID, deny ID, revoke DEVICE, stop"
        );
        let mut id = 0;
        loop {
            tokio::select! {
                line=rx.recv()=>{
                    let Some(line)=line else{break};
                    id+=1;
                    let Some((method,params))=command(&line) else{
                        eprintln!("Unknown command or invalid configuration file");
                        continue
                    };
                    match call(&mut client,id,method,params).await{
                        Ok(value)=>println!("{value}"),
                        Err(error)=>eprintln!("Relay command failed: {error}"),
                    }
                }
                frame=client.recv()=>{
                    let Some(frame)=frame else{break};
                    if let arco_core::server::DesktopFrame::Event(event)=frame &&
                        let arco_proto::rpc::ServerEvent::RemoteUpdated{status}=event.as_ref() {
                        println!("Relay online: {}",status.relay_online);
                        if let Some(pair)=&status.relay_pairing{
                            println!("Compare {} on both devices before 'approve {}' (expires {})",pair.fingerprint,pair.invitation_id,pair.expires_at);
                        }
                    }
                }
            }
        }
    }))
}

fn command(line: &str) -> Option<(&'static str, Value)> {
    let (verb, arg) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    Some(match verb {
        "configure" => (
            "remote.configureRelay",
            serde_json::from_slice(&std::fs::read(arg).ok()?).ok()?,
        ),
        "start" => ("remote.set", json!({"enabled":true,"relayProfileId":arg})),
        "invite" => ("remote.createRelayInvitation", json!({"profileId":arg})),
        "status" => ("remote.status", json!({})),
        "approve" | "deny" => (
            "remote.answerRelayPairing",
            json!({"invitationId":arg,"allow":verb=="approve"}),
        ),
        "revoke" => ("remote.revokeDevice", json!({"deviceId":arg})),
        "stop" if arg.is_empty() => ("remote.set", json!({"enabled":false})),
        _ => return None,
    })
}
async fn call(
    client: &mut DesktopConnection,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value> {
    client
        .send(json!({"id":id,"method":method,"params":params}).to_string())
        .await?;
    while let Some(frame) = client.recv().await {
        let value: Value = serde_json::from_str(&frame.text()?)?;
        if value["id"] == id {
            if let Some(error) = value.get("error") {
                return Err(error.to_string().into());
            }
            return Ok(value["result"].clone());
        }
    }
    Err("Local connection closed".into())
}
