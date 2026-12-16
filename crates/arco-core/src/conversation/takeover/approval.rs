//! Check the reviewed labels and quoted text before recording a transfer.
use super::{Intent, Result, bad_request, command, internal, redact};
use arco_proto::conversation::Preview;

pub(super) fn verify_quotes(intent: &Intent, preview: &Preview, text: &str) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    if !intent.allow_transfer || command(&intent.content) {
        return Err(bad_request("Transfer not authorized for this message"));
    }
    if preview
        .access
        .iter()
        .filter(|label| label.starts_with("Earlier source · "))
        .any(|label| !intent.approved_sources.contains(label))
    {
        return Err(bad_request(
            "Review every earlier account before transferring context",
        ));
    }
    let Some((rows, "")) = arco_proto::conversation::split_handoff(text) else {
        return Err(bad_request(
            "Keep the quoted handoff format or clear all context",
        ));
    };
    let labels = preview
        .sections
        .iter()
        .map(|s| (s.source.as_str(), s.kind.as_str()))
        .collect::<std::collections::HashSet<_>>();
    for row in rows.lines() {
        let [origin, role, quote]: [String; 3] = serde_json::from_str(row).map_err(internal)?;
        if !labels.contains(&(origin.as_str(), role.as_str())) || redact(&quote) != quote {
            return Err(bad_request(
                "Review the quoted source, labels and sensitive values",
            ));
        }
    }
    Ok(())
}
