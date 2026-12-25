//! Gives a Pi process Arco's child tools, through an extension that registers their server.
use super::*;
use arco_agent_api::children::ToolServer;

const SCRIPT: &str = include_str!("children.ts");
const URL: &str = "ARCO_CHILD_TOOLS_URL";

/// Has the process load the extension when it starts, if the user allowed child sessions.
pub(crate) fn attach(spec: &mut SpawnSpec, folder: &Path) -> Result<()> {
    let Some(server) = ToolServer::offered().filter(|_| !folder.as_os_str().is_empty()) else {
        return Ok(());
    };
    let script = place(folder, "children.ts", SCRIPT.as_bytes())?;
    spec.args.extend(["--extension".into(), script.into()]);
    spec.env.insert(URL.into(), server.url.into());
    spec.env
        .insert(ToolServer::TOKEN.into(), server.token.into());
    Ok(())
}
