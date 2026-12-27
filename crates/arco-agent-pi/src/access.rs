//! What Pi may do without asking. Pi itself never asks, so an extension of Arco's holds every tool
//! call until it is decided here. The level can change while a conversation runs.
use super::*;
use arco_proto::{
    ACCESS_OPTION, ConfigCategory, ConfigChoice, ConfigOption, InteractionRequest,
    PermissionOption, PermissionOptionKind, RequestBody,
};
use serde_json::json;

const SCRIPT: &str = include_str!("access.ts");
const TITLE: &str = "arco:access";

pub(crate) const ALLOW: &str = "allow";
const ALWAYS: &str = "always";
const DENY: &str = "deny";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Access {
    Ask,
    Edits,
    /// How Pi works by itself.
    #[default]
    Never,
}

const LEVELS: [(Access, &str, &str, &str); 3] = [
    (
        Access::Ask,
        "ask",
        "Ask every time",
        "Pi reads and searches. It asks before every change and command.",
    ),
    (
        Access::Edits,
        "accept-edits",
        "Accept edits",
        "Pi also changes files in the conversation's folder. It asks before every command.",
    ),
    (
        Access::Never,
        "never",
        "Never ask",
        "Pi runs every change and command right away.",
    ),
];

impl Access {
    pub fn read(value: &str) -> Option<Self> {
        let level = LEVELS.iter().find(|(_, known, ..)| *known == value)?;
        Some(level.0)
    }

    /// `held` says that the extension is there. Without it Pi cannot be made to ask.
    pub fn option(self, held: bool) -> ConfigOption {
        let levels = LEVELS.iter().filter(|level| held || level.0 == Self::Never);
        let current = LEVELS.iter().find(|level| level.0 == self);
        ConfigOption {
            id: ACCESS_OPTION.into(),
            name: "Permissions".into(),
            description: None,
            category: ConfigCategory::Mode,
            current_value: current.map_or("", |level| level.1).into(),
            choices: levels
                .map(|(level, value, name, description)| ConfigChoice {
                    value: (*value).into(),
                    name: (*name).into(),
                    description: Some((*description).into()),
                    group: None,
                    danger: *level == Self::Never,
                })
                .collect(),
        }
    }
}

/// Has the process load the extension when it starts.
pub(crate) fn attach(spec: &mut SpawnSpec, folder: &Path) -> Result<()> {
    if folder.as_os_str().is_empty() {
        return Ok(());
    }
    let script = place(folder, "access.ts", SCRIPT.as_bytes())?;
    spec.args.extend(["--extension".into(), script.into()]);
    Ok(())
}

/// Pi reports this when the extension is at work.
pub(crate) fn is_held(record: &Value) -> bool {
    record["method"] == "setStatus" && record["statusKey"] == TITLE
}

/// A tool call that waits for a decision.
#[derive(Clone, Debug, Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Call {
    id: String,
    tool: String,
    paths: Vec<Value>,
    command: Option<Value>,
    input: Option<String>,
}

impl Call {
    /// The call that this question of an extension is about, when it is Arco's extension that asks.
    pub fn read(record: &Value) -> Option<Self> {
        let ours = record["type"] == "extension_ui_request"
            && record["method"] == "input"
            && record["title"] == TITLE;
        // What cannot be read has no name, and so the user decides about it.
        let call = string(record, "placeholder").unwrap_or_default();
        ours.then(|| serde_json::from_str(call).unwrap_or_default())
    }

    /// Tools that change nothing, and those the user allowed with child sessions. The calls that a
    /// script makes are decided one by one.
    pub fn only_reads(&self) -> bool {
        let tools = ["read", "grep", "find", "ls", "codemode", "tool_search"];
        tools.contains(&self.tool.as_str()) || arco_agent_api::children::is_own(&self.tool)
    }

    pub fn edits(&self) -> bool {
        matches!(self.tool.as_str(), "edit" | "write")
    }

    /// Whether an edit stays in the folder and out of the settings that run code by themselves.
    pub fn stays_in(&self, folder: &Path) -> bool {
        let inside = |path: &Value| path.as_str().is_some_and(|path| leads_into(folder, path));
        self.edits() && !self.paths.is_empty() && self.paths.iter().all(inside)
    }

    /// What the user allows with "Allow for this session": the same command, or the same tool.
    pub fn key(&self) -> String {
        json!([self.tool, self.command]).to_string()
    }

    /// `lasting` offers to allow it for the rest of the session.
    pub fn request(&self, id: &str, lasting: bool) -> InteractionRequest {
        let text = |value: &Value| match value.as_str() {
            Some(text) => text.to_owned(),
            None => value.to_string(),
        };
        let title = match self.tool.as_str() {
            "bash" | "powershell" => "Approve command execution".into(),
            _ if self.edits() => "Approve file changes".into(),
            tool => format!("Allow {tool}?"),
        };
        let paths: Vec<_> = self.paths.iter().map(text).collect();
        let command = self.command.as_ref().map(text);
        let detail = command.or_else(|| self.input.clone());
        let detail = detail.unwrap_or_else(|| paths.join("\n"));
        let choices = [
            (ALLOW, "Allow once", PermissionOptionKind::AllowOnce),
            (
                ALWAYS,
                "Allow for this session",
                PermissionOptionKind::AllowAlways,
            ),
            (DENY, "Deny", PermissionOptionKind::RejectOnce),
        ];
        let choices = choices
            .into_iter()
            .filter(|(id, ..)| lasting || *id != ALWAYS);
        InteractionRequest {
            request_id: id.into(),
            call_id: Some(self.id.clone()).filter(|id| !id.is_empty()),
            title,
            detail: Some(detail).filter(|text| !text.is_empty()),
            body: RequestBody::Permission {
                options: choices
                    .map(|(id, label, kind)| PermissionOption {
                        id: id.into(),
                        label: label.into(),
                        kind,
                    })
                    .collect(),
            },
            resolution: None,
        }
    }
}

/// What the extension is told for a choice, and whether the choice lasts.
pub(crate) fn answer(choice: &str) -> Option<(Value, bool)> {
    let value = match choice {
        ALLOW | ALWAYS => ALLOW,
        DENY => "The user did not allow this.",
        _ => return None,
    };
    Some((json!({"value": value}), choice == ALWAYS))
}

/// Whether a path of a tool leads into the folder, links followed. Pi also takes `~`, addresses
/// and other spellings, which are left to the user.
fn leads_into(folder: &Path, path: &str) -> bool {
    let drive = path.as_bytes().get(1) == Some(&b':');
    let rooted = path.as_bytes().get(2).is_some_and(|c| b"/\\".contains(c));
    let rest = if drive && rooted { &path[2..] } else { path };
    let odd = |c: char| c == ':' || c.is_control() || (c.is_whitespace() && c != ' ');
    if path.trim() != path || path.is_empty() || path.starts_with(['~', '@']) || rest.contains(odd)
    {
        return false;
    }
    let Ok(root) = folder.canonicalize() else {
        return false;
    };
    // A new file has no place of its own yet, and its nearest folder decides.
    let mut place = root.join(path);
    let mut missing = Vec::new();
    let place = loop {
        match place.canonicalize() {
            Ok(place) => break place,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Some(name) = place.file_name() else {
                    return false;
                };
                missing.push(name.to_owned());
                if !place.pop() {
                    return false;
                }
            }
            Err(_) => return false,
        }
    };
    let Ok(below) = place.strip_prefix(&root) else {
        return false;
    };
    let names = below
        .iter()
        .chain(missing.iter().map(|name| name.as_os_str()));
    let runs_code = |name: &std::ffi::OsStr| {
        let settings = [".git", ".pi"];
        settings.iter().any(|own| name.eq_ignore_ascii_case(own))
    };
    !names.into_iter().any(runs_code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(value: Value) -> Call {
        let record = json!({"type": "extension_ui_request", "method": "input", "title": TITLE,
            "placeholder": value.to_string()});
        Call::read(&record).unwrap()
    }

    #[test]
    fn only_an_edit_inside_the_folder_goes_through() {
        let place = tempfile::tempdir().unwrap();
        let (folder, other) = (place.path().join("work"), place.path().join("other"));
        for path in [folder.join("src"), folder.join(".git"), other.clone()] {
            std::fs::create_dir_all(path).unwrap();
        }
        let stays = |tool: &str, path: Value| {
            call(json!({"id": "1", "tool": tool, "paths": [path]})).stays_in(&folder)
        };
        let whole = |path: &Path| json!(path.to_string_lossy());
        for path in [
            json!("a.txt"),
            json!("src/new/deep.rs"),
            json!("src/../b.txt"),
            json!("with space.txt"),
            whole(&folder.join("src/c.rs")),
        ] {
            assert!(stays("write", path.clone()), "{path}");
        }
        for path in [
            json!("../other/a.txt"),
            json!("new/../../other/a.txt"),
            whole(&other.join("a.txt")),
            json!(".git/hooks/pre-commit"),
            json!("sub/.GIT/config"),
            json!(".pi/extensions/x.ts"),
            json!("~/a.txt"),
            json!("@a.txt"),
            json!("file:///a.txt"),
            json!("a.txt:stream"),
            json!("C:a.txt"),
            json!(" a.txt"),
            json!("a\u{a0}b.txt"),
            json!(""),
            json!(7),
        ] {
            assert!(!stays("edit", path.clone()), "{path}");
        }
        assert!(!stays("read", json!("a.txt")));
        assert!(!call(json!({"tool": "edit"})).stays_in(&folder));
        // Both names of the path count.
        let both = json!({"tool": "edit", "paths": ["a.txt", "../other/a.txt"]});
        assert!(!call(both).stays_in(&folder));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_folder_is_followed() {
        let place = tempfile::tempdir().unwrap();
        let folder = place.path().join("work");
        std::fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(place.path(), folder.join("out")).unwrap();
        assert!(!leads_into(&folder, "out/a.txt"));
        assert!(leads_into(&folder, "out/work/a.txt"));
    }

    #[test]
    fn a_tool_that_is_only_named_like_one_of_arco_is_asked_about() {
        for own in ["arco_start_child", "mcp__arco__arco_start_child"] {
            assert!(call(json!({"tool": own})).only_reads(), "{own}");
        }
        assert!(!call(json!({"tool": "mcp__other__arco_start_child"})).only_reads());
    }

    #[test]
    fn a_question_says_what_it_is_about() {
        let run = call(json!({"id": "c1", "tool": "bash", "command": "cargo test"}));
        let request = run.request("r1", true);
        assert_eq!(request.call_id.as_deref(), Some("c1"));
        assert_eq!(request.detail.as_deref(), Some("cargo test"));
        let other = call(json!({"id": "c2", "tool": "bash", "command": "cargo build"}));
        assert_ne!(run.key(), other.key());
        let RequestBody::Permission { options } = call(json!({"tool": "write", "paths": ["/a"]}))
            .request("r2", false)
            .body
        else {
            panic!("no permission");
        };
        assert_eq!(options.len(), 2);
        // Somebody else's question is not taken for one of Arco's, and a broken one is asked.
        let foreign = json!({"type": "extension_ui_request", "method": "input", "title": "Name"});
        assert!(Call::read(&foreign).is_none());
        let broken = json!({"type": "extension_ui_request", "method": "input", "title": TITLE});
        let broken = Call::read(&broken).unwrap();
        assert!(!broken.only_reads() && !broken.edits());
        assert!(answer("other").is_none());
    }

    #[test]
    fn without_the_extension_pi_only_offers_what_it_does() {
        let values = |held| -> Vec<_> {
            let option = Access::Never.option(held);
            option.choices.into_iter().map(|c| c.value).collect()
        };
        assert_eq!(values(false), ["never"]);
        assert_eq!(values(true), ["ask", "accept-edits", "never"]);
        assert_eq!(Access::read("never"), Some(Access::default()));
    }
}
