//! Register child and computer tools independently through a single Pi extension.
use super::*;
use arco_agent_api::children::ToolServer;

const SCRIPT: &str = include_str!("children.ts");
const URL: &str = "ARCO_CHILD_TOOLS_URL";

/// The extension removes both credentials before Pi launches user commands.
pub(crate) fn attach(spec: &mut SpawnSpec, folder: &Path) -> Result<()> {
    let child = ToolServer::offered();
    let computer = ToolServer::computer();
    if folder.as_os_str().is_empty() || (child.is_none() && computer.is_none()) {
        return Ok(());
    }
    let script = place(folder, "children.ts", SCRIPT.as_bytes())?;
    spec.args.extend(["--extension".into(), script.into()]);
    for (server, url, token) in [
        (child, URL, ToolServer::TOKEN),
        (computer, "ARCO_COMPUTER_URL", ToolServer::COMPUTER_TOKEN),
    ] {
        if let Some(server) = server {
            spec.env.insert(url.into(), server.url.into());
            spec.env.insert(token.into(), server.token.into());
        }
    }
    Ok(())
}
