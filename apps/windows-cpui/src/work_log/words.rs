//! What a step does, in words: for the steps that are done, one phrase each or one for the group,
//! and for the step under way, the line above the composer.
use super::{Tool, Tools};
use crate::{assets, inline_images::is_image_tool, work_projection::Totals};
use arco_proto::{ToolCall, ToolContent, ToolKind};

/// What a call works on, short enough for a phrase: a file's own name, or the program that runs.
fn object(tool: &Tool) -> &str {
    let call = &tool.call;
    let last = |path: &'_ str| path.rsplit(['/', '\\']).next().map_or(0, str::len);
    let file = |path: &'_ str| last(path) > 0;
    match call.kind {
        ToolKind::Read | ToolKind::Edit | ToolKind::Delete | ToolKind::Move => {
            let path = call
                .locations
                .first()
                .map(|at| at.path.as_str())
                .or_else(|| {
                    call.content.iter().find_map(|part| match part {
                        ToolContent::Diff { path, .. } => Some(path.as_str()),
                        _ => None,
                    })
                })
                .filter(|path| file(path));
            // A title can be a path, or words around one.
            let path = path.or_else(|| {
                let title = call.title.trim();
                (!title.contains(char::is_whitespace) && file(title)).then_some(title)
            });
            path.map_or_else(|| tool.caption(), |path| &path[path.len() - last(path)..])
        }
        _ => tool.caption(),
    }
}

/// The file that a step reads or changes, and the end of the folder it is in.
pub(super) fn file(tool: &Tool) -> Option<(&str, String)> {
    let call = &tool.call;
    if !matches!(
        call.kind,
        ToolKind::Read | ToolKind::Edit | ToolKind::Delete | ToolKind::Move
    ) {
        return None;
    }
    let diff = || {
        call.content.iter().find_map(|part| match part {
            ToolContent::Diff { path, .. } => Some(path.as_str()),
            _ => None,
        })
    };
    let title = call.title.trim();
    let bare = || (!title.contains(char::is_whitespace)).then_some(title);
    let path = call.locations.first().map(|at| at.path.as_str());
    let path = path.or_else(diff).or_else(bare)?;
    let cut = path.rfind(['/', '\\'])?;
    let (folder, name) = (&path[..cut], &path[cut + 1..]);
    if name.is_empty() {
        return None;
    }
    let parts: Vec<_> = folder
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let shown = &parts[parts.len().saturating_sub(2)..];
    Some((name, shown.join("/")))
}

fn fill(key: &'static str, name: &str) -> String {
    assets::t(key).replace("{name}", name)
}

/// The step, done. `None` for a kind that its own title describes best.
pub(super) fn done(tool: &Tool) -> Option<String> {
    let key = match tool.call.kind {
        _ if is_image_tool(&tool.call) => return None,
        ToolKind::Read => "group.readName",
        ToolKind::Search => "group.searchedName",
        ToolKind::Edit => "group.editedName",
        ToolKind::Execute => "group.ranName",
        _ => return None,
    };
    let name = object(tool);
    (!name.is_empty()).then(|| fill(key, name))
}

/// The step, under way.
pub(crate) fn now(tool: &Tool) -> String {
    let call: &ToolCall = &tool.call;
    if is_image_tool(call) && call.name.as_deref() == Some("imageGeneration") {
        return assets::t("item.generatingImage").to_owned();
    }
    let name = object(tool);
    if name.is_empty() {
        return assets::t("now.work").to_owned();
    }
    if crate::child::is_wait(call) {
        return assets::t("now.children").to_owned();
    }
    if !call.child_thread_ids.is_empty() {
        return fill("now.child", name);
    }
    match call.kind {
        ToolKind::Read => fill("now.read", name),
        ToolKind::Search => fill("now.search", name),
        ToolKind::Edit => fill("now.edit", name),
        ToolKind::Execute => fill("now.run", name),
        ToolKind::Fetch => assets::t("now.web").to_owned(),
        _ => fill("now.tool", name),
    }
}

/// One part of a group's summary, with the icon of such a step and the lines it changed.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Part {
    pub icon: &'static str,
    pub text: String,
    pub changes: Option<(String, String)>,
}

/// What a group did. A file or command that is the only one of its kind goes by its name.
pub(super) fn parts(stats: Totals, single: impl Fn(usize) -> Option<String>) -> Vec<Part> {
    let changes = (stats.additions > 0 || stats.deletions > 0).then(|| {
        (
            format!("+{}", stats.additions),
            format!("−{}", stats.deletions),
        )
    });
    [
        (stats.read, "file-text", "group.readOne", "group.read"),
        (stats.edits, "file-pen", "group.editedOne", "group.edited"),
        (stats.commands, "terminal", "group.ranOne", "group.ran"),
        (stats.web, "globe", "group.webOne", "group.web"),
        (stats.images, "image", "group.imagesOne", "group.images"),
    ]
    .into_iter()
    .enumerate()
    .filter(|(_, (count, ..))| *count > 0)
    .map(|(kind, (count, icon, one, many))| Part {
        icon,
        text: (count == 1)
            .then(|| single(kind))
            .flatten()
            .unwrap_or_else(|| super::counted(count, one, many)),
        changes: changes.clone().filter(|_| kind == 1),
    })
    .collect()
}

impl Tools<'_> {
    /// The only step of a kind among `steps`: 0 for a file that was read or a search, 1 for an
    /// edit and 2 for a command.
    pub(crate) fn only(&self, steps: std::ops::Range<u64>, kind: usize) -> Option<String> {
        let from = self
            .rows
            .binary_search_by(|(at, _)| at.cmp(&steps.start))
            .unwrap_or_else(|at| at);
        (from..self.rows.len())
            .map(|at| &self.rows[at])
            .take_while(|(at, _)| *at < steps.end)
            .filter_map(|(_, id)| self.tools.get(id))
            .filter(|tool| !is_image_tool(&tool.call))
            .find(|tool| match tool.call.kind {
                ToolKind::Read | ToolKind::Search => kind == 0,
                ToolKind::Edit | ToolKind::Delete | ToolKind::Move => kind == 1,
                ToolKind::Execute => kind == 2,
                _ => false,
            })
            .and_then(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(kind: &str, title: &str, extra: serde_json::Value) -> Tool {
        let mut call = json!({"callId":"call","kind":kind,"title":title,"status":"completed",
            "content":[],"locations":[],"childThreadIds":[]});
        call.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        Tool::new(serde_json::from_value(call).unwrap())
    }

    #[test]
    fn a_step_goes_by_the_file_or_program_it_works_on() {
        assets::set_current(&json!({"language":"en"}), false);
        let command =
            json!({"content":[{"type":"terminal","command":"cargo test --locked","output":""}]});
        for (call, was, is) in [
            (
                tool(
                    "read",
                    "Read src/a/run.rs",
                    json!({"locations":[{"path":"C:\\work\\src\\a\\run.rs"}]}),
                ),
                Some("Read run.rs"),
                "Reading run.rs",
            ),
            (
                tool("read", "src/a/run.rs", json!({})),
                Some("Read run.rs"),
                "Reading run.rs",
            ),
            (
                tool(
                    "edit",
                    "Edit files",
                    json!({"content":[{"type":"diff","path":"src/store.rs"}]}),
                ),
                Some("Edited store.rs"),
                "Editing store.rs",
            ),
            (
                tool("search", "import_state", json!({})),
                Some("Searched import_state"),
                "Searching import_state",
            ),
            (
                tool("execute", "cargo test --locked", command),
                Some("Ran cargo test"),
                "Running cargo test",
            ),
            (
                tool("mcp", "list issues", json!({})),
                None,
                "Using list issues",
            ),
            (
                tool("fetch", "https://example.com", json!({})),
                None,
                "Browsing the web",
            ),
            (
                tool(
                    "other",
                    "Generated image",
                    json!({"name":"imageGeneration"}),
                ),
                None,
                "Generating image",
            ),
            (
                tool(
                    "agent",
                    "Check the copy",
                    json!({"childThreadIds":["codex:child"]}),
                ),
                None,
                "Waiting for Check the copy",
            ),
            (tool("execute", "", json!({})), None, "Working"),
        ] {
            assert_eq!(done(&call).as_deref(), was, "{}", call.call.title);
            assert_eq!(now(&call), is, "{}", call.call.title);
        }
    }

    #[test]
    fn a_group_names_what_it_did_once_and_counts_the_rest() {
        assets::set_current(&json!({"language":"en"}), false);
        let stats = Totals {
            items: 9,
            read: 1,
            edits: 1,
            commands: 3,
            additions: 12,
            deletions: 4,
            ..Totals::default()
        };
        let parts = parts(stats, |kind| {
            (kind == 1).then(|| "Edited run.rs".to_owned())
        });
        let text: Vec<_> = parts.iter().map(|part| part.text.as_str()).collect();
        assert_eq!(text, ["Read 1 file", "Edited run.rs", "Ran 3 commands"]);
        let changed = |part: &Part| part.changes.clone();
        assert_eq!(changed(&parts[1]), Some(("+12".into(), "−4".into())));
        assert_eq!((changed(&parts[0]), changed(&parts[2])), (None, None));
    }
}
