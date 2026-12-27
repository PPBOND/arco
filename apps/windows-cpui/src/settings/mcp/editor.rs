//! A server that the user describes: a command as in a terminal, an address, or the configuration
//! that its instructions show. Values never stay in what is saved here, only their names do.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Command,
    Address,
    Json,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Variable {
    pub name: String,
    pub value: String,
}

/// A server, and the values that the user gave for its variables.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Entry {
    pub server: McpServer,
    pub values: BTreeMap<String, String>,
}

/// What is wrong with what was typed: a text, and what it is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wrong(pub &'static str, pub String);

impl Wrong {
    fn new(key: &'static str) -> Self {
        Self(key, String::new())
    }

    pub fn text(&self) -> String {
        assets::t(self.0).replace("{name}", &self.1)
    }
}

type Parsed<T> = Result<T, Wrong>;

#[derive(Default)]
pub(super) struct Editor {
    /// The server as it is now, when an existing one is changed. It keeps its name, which its keys
    /// and its sign-ins go by.
    pub original: Option<McpServer>,
    pub kind: Kind,
    pub name: String,
    pub command: String,
    pub address: String,
    pub variables: Vec<Variable>,
    /// The key that goes with an address.
    pub token: String,
    pub json: String,
    /// What the configuration above says, read again when it changes.
    read: Option<(String, Parsed<Vec<Entry>>)>,
    pub wrong: Option<Wrong>,
}

impl Editor {
    pub fn of(server: &McpServer) -> Self {
        let variables = server.env_vars.iter().map(|name| Variable {
            name: name.clone(),
            value: String::new(),
        });
        Self {
            kind: if server.url.is_empty() {
                Kind::Command
            } else {
                Kind::Address
            },
            name: server.name.clone(),
            command: join(&server.command, &server.args),
            address: server.url.clone(),
            variables: variables.collect(),
            original: Some(server.clone()),
            ..Self::default()
        }
    }

    /// The variable that the key of an address is kept under.
    pub fn token_name(&self) -> String {
        let original = self.original.as_ref().map(|server| &server.bearer_env);
        let kept = original.filter(|name| !name.is_empty()).cloned();
        kept.unwrap_or_else(|| token_variable(self.name.trim()))
    }

    /// What the configuration says so far. Nothing before the user typed one.
    pub fn json_entries(&mut self) -> Option<&Parsed<Vec<Entry>>> {
        if self.json.trim().is_empty() {
            return None;
        }
        if self
            .read
            .as_ref()
            .is_none_or(|(text, _)| *text != self.json)
        {
            self.read = Some((self.json.clone(), import(&self.json)));
        }
        self.read.as_ref().map(|(_, read)| read)
    }

    pub fn entries(&mut self) -> Parsed<Vec<Entry>> {
        if self.kind == Kind::Json {
            let read = self.json_entries().cloned();
            return read.unwrap_or_else(|| Err(Wrong::new("mcp.bad.jsonNone")));
        }
        let mut entry = Entry {
            server: McpServer {
                name: self.name.trim().into(),
                enabled: true,
                ..McpServer::default()
            },
            ..Entry::default()
        };
        if self.kind == Kind::Command {
            let mut parts = split(&self.command)?.into_iter();
            entry.server.command = parts.next().unwrap_or_default();
            entry.server.args = parts.collect();
            for variable in &self.variables {
                let (name, value) = (variable.name.trim(), variable.value.trim());
                if name.is_empty() && value.is_empty() {
                    continue;
                }
                entry.server.env_vars.push(name.into());
                if !value.is_empty() {
                    entry.values.insert(name.into(), value.into());
                }
            }
        } else {
            entry.server.url = self.address.trim().into();
            let had = self.original.as_ref();
            let had = had.is_some_and(|server| !server.bearer_env.is_empty());
            let token = self.token.trim();
            if had || !token.is_empty() {
                entry.server.bearer_env = self.token_name();
            }
            if !token.is_empty() {
                entry
                    .values
                    .insert(entry.server.bearer_env.clone(), token.into());
            }
        }
        check(&entry)?;
        Ok(vec![entry])
    }
}

fn check(entry: &Entry) -> Parsed<()> {
    let server = std::slice::from_ref(&entry.server);
    arco_core::mcp::validate(server).map_err(|reason| Wrong::new(invalid(reason)))?;
    let broken = |value: &&String| {
        value.len() > arco_core::mcp::MAX_KEY || value.trim().contains(char::is_control)
    };
    if entry.values.values().any(|value| broken(&value)) {
        return Err(Wrong::new("mcp.bad.key"));
    }
    Ok(())
}

/// Splits a command as a terminal does. Backslashes belong to the paths of Windows, so only
/// quotes hold parts together.
pub(super) fn split(line: &str) -> Parsed<Vec<String>> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut begun = false;
    let mut quote = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(end) if c == end => quote = None,
            Some('"') if c == '\\' && chars.peek() == Some(&'"') => {
                part.extend(chars.next());
            }
            Some(_) => part.push(c),
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                begun = true;
            }
            None if c.is_whitespace() => {
                if std::mem::take(&mut begun) {
                    parts.push(std::mem::take(&mut part));
                }
            }
            None => {
                part.push(c);
                begun = true;
            }
        }
    }
    if quote.is_some() {
        return Err(Wrong::new("mcp.bad.quotes"));
    }
    if begun {
        parts.push(part);
    }
    Ok(parts)
}

/// A command as [`split`] reads it back.
pub(super) fn join(command: &str, args: &[String]) -> String {
    let quoted = |part: &str| {
        let plain = |c: char| !c.is_whitespace() && !matches!(c, '"' | '\'');
        if !part.is_empty() && part.chars().all(plain) {
            part.to_owned()
        } else {
            // Before the closing quotation mark, a backslash would keep the part open.
            let body = part.trim_end_matches('\\');
            let end = &part[body.len()..];
            format!("\"{}\"{end}", body.replace('"', "\\\""))
        }
    };
    if command.is_empty() {
        return String::new();
    }
    let parts = std::iter::once(command).chain(args.iter().map(String::as_str));
    parts.map(quoted).collect::<Vec<_>>().join(" ")
}

/// Fields of other programs that change nothing about how a server is reached.
const HARMLESS: [&str; 12] = [
    "type",
    "enabled",
    "disabled",
    "name",
    "description",
    "timeout",
    "startup_timeout_sec",
    "tool_timeout_sec",
    "autoApprove",
    "alwaysAllow",
    "tools",
    "note",
];

/// The name of a variable that a value refers to, as `${NAME}` or `${env:NAME}`.
fn reference(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("${")?.strip_suffix('}')?;
    Some(inner.strip_prefix("env:").unwrap_or(inner))
}

/// Instructions show where a key belongs instead of a real one.
fn stand_in(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let marks = [
        "your",
        "xxx",
        "...",
        "<",
        "replace",
        "api_key_here",
        "token_here",
    ];
    value.trim().is_empty() || marks.iter().any(|mark| lower.contains(mark))
}

fn is_server(value: &Value) -> bool {
    ["command", "url", "httpUrl", "serverUrl"]
        .iter()
        .any(|key| value[*key].is_string())
}

/// Reads servers out of the configuration formats that programs share.
pub(super) fn import(text: &str) -> Parsed<Vec<Entry>> {
    let text = text.trim();
    if text.len() > 64 * 1024 {
        return Err(Wrong::new("mcp.bad.json"));
    }
    // Many instructions show only the inner part.
    let bare = || {
        let wrapped = format!("{{{}}}", text.trim_end_matches(','));
        serde_json::from_str::<Value>(&wrapped)
    };
    let value: Value = serde_json::from_str(text)
        .or_else(|_| bare())
        .map_err(|_| Wrong::new("mcp.bad.json"))?;
    let places = [
        &value["mcpServers"],
        &value["servers"],
        &value["mcp"]["servers"],
        &value["mcp"],
        &value,
    ];
    let has_servers = |place: &&&Value| {
        let mut entries = place.as_object().into_iter().flat_map(|map| map.values());
        entries.any(is_server)
    };
    let servers = places.iter().find(has_servers);
    let servers = servers.and_then(|place| place.as_object());
    let servers = servers.ok_or_else(|| Wrong::new("mcp.bad.jsonNone"))?;
    servers
        .iter()
        .map(|(name, fields)| {
            let entry = read(name, fields)?;
            check(&entry)?;
            Ok(entry)
        })
        .collect()
}

fn read(name: &str, fields: &Value) -> Parsed<Entry> {
    let fields = fields.as_object();
    let fields = fields.ok_or_else(|| Wrong::new("mcp.bad.jsonNone"))?;
    let unknown = |field: &str| Wrong("mcp.bad.jsonField", field.to_owned());
    let texts = |field: &str, value: &Value| {
        let list = value.as_array().ok_or_else(|| unknown(field))?;
        let text = |item: &Value| item.as_str().map(str::to_owned);
        let list: Option<Vec<_>> = list.iter().map(text).collect();
        list.ok_or_else(|| unknown(field))
    };
    if fields.get("type").is_some_and(|kind| kind == "sse") {
        return Err(Wrong::new("mcp.bad.sse"));
    }
    let mut entry = Entry {
        server: McpServer {
            name: safe_name(name),
            enabled: true,
            ..McpServer::default()
        },
        ..Entry::default()
    };
    for (field, value) in fields {
        let text = || value.as_str().ok_or_else(|| unknown(field));
        match field.as_str() {
            "command" => text()?.clone_into(&mut entry.server.command),
            "url" | "httpUrl" | "serverUrl" => text()?.clone_into(&mut entry.server.url),
            "args" => entry.server.args = texts(field, value)?,
            "envVars" | "env_vars" => entry.server.env_vars.extend(texts(field, value)?),
            "bearerEnv" | "bearer_token_env_var" => {
                text()?.clone_into(&mut entry.server.bearer_env);
            }
            "env" => {
                for (name, value) in value.as_object().ok_or_else(|| unknown(field))? {
                    let value = match value {
                        Value::String(value) => value.clone(),
                        Value::Number(_) | Value::Bool(_) => value.to_string(),
                        _ => return Err(unknown(field)),
                    };
                    entry.server.env_vars.push(name.clone());
                    match reference(&value) {
                        Some(other) if other == name => {}
                        Some(other) => return Err(unknown(other)),
                        None if stand_in(&value) => {}
                        None => drop(entry.values.insert(name.clone(), value)),
                    }
                }
            }
            "headers" | "http_headers" => {
                for (header, value) in value.as_object().ok_or_else(|| unknown(field))? {
                    let value = value.as_str().unwrap_or_default();
                    let token = value.strip_prefix("Bearer ");
                    let token = token.filter(|_| header.eq_ignore_ascii_case("authorization"));
                    let Some(token) = token else {
                        return Err(Wrong("mcp.bad.header", header.clone()));
                    };
                    let known = reference(token.trim());
                    let variable = known.map_or_else(|| token_variable(name), str::to_owned);
                    if known.is_none() && !stand_in(token) {
                        entry.values.insert(variable.clone(), token.trim().into());
                    }
                    entry.server.bearer_env = variable;
                }
            }
            field if HARMLESS.contains(&field) => {}
            field => return Err(unknown(field)),
        }
    }
    entry.server.env_vars.dedup();
    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_reads_back_as_it_was_written() {
        for (line, parts) in [
            ("npx -y demo", &["npx", "-y", "demo"][..]),
            (
                r#""C:\My Apps\x.exe" --dir 'D:\a b' "#,
                &[r"C:\My Apps\x.exe", "--dir", r"D:\a b"],
            ),
            (
                r#"x "say \"hi\"" "" --a="b c""#,
                &["x", r#"say "hi""#, "", "--a=b c"],
            ),
            (r"C:\tools\x.exe C:\", &[r"C:\tools\x.exe", r"C:\"]),
            ("   ", &[]),
        ] {
            let split_up = split(line).unwrap();
            assert_eq!(split_up, parts, "{line}");
            if let Some((command, args)) = split_up.split_first() {
                assert_eq!(split(&join(command, args)).unwrap(), parts, "{line}");
            }
        }
        assert!(split("x \"open").is_err());
    }

    #[test]
    fn a_folder_that_ends_with_a_backslash_reads_back() {
        let server = McpServer {
            name: "files".into(),
            enabled: true,
            command: "npx".into(),
            args: vec!["-y".into(), r"C:\My Docs\".into()],
            ..Default::default()
        };
        let mut editor = Editor::of(&server);
        assert_eq!(editor.entries().unwrap()[0].server, server);
    }

    #[test]
    fn configurations_of_other_programs_are_read() {
        let one = |text: &str| import(text).unwrap().remove(0);
        let entry = one(
            r#"{"mcpServers":{"brave search":{"command":"npx","args":["-y","demo"],
            "env":{"BRAVE_API_KEY":"real-key","REGION":"${REGION}","OTHER":"<your key>"},"disabled":false}}}"#,
        );
        assert_eq!(entry.server.name, "brave-search");
        assert_eq!(entry.server.args, ["-y", "demo"]);
        assert_eq!(entry.server.env_vars, ["BRAVE_API_KEY", "REGION", "OTHER"]);
        assert_eq!(
            entry.values,
            [("BRAVE_API_KEY".to_owned(), "real-key".to_owned())].into()
        );
        assert!(!json!(entry.server).to_string().contains("real-key"));
        // The inner part alone, as many instructions print it.
        let entry = one(
            r#""github": {"type":"http","url":"https://api.githubcopilot.com/mcp/","headers":{"Authorization":"Bearer abc"}},"#,
        );
        assert_eq!(entry.server.bearer_env, "GITHUB_TOKEN");
        assert_eq!(entry.values["GITHUB_TOKEN"], "abc");
        let entry = one(
            r#"{"servers":{"a":{"url":"https://demo.test/mcp","headers":{"Authorization":"Bearer ${MY_TOKEN}"}}}}"#,
        );
        assert_eq!(entry.server.bearer_env, "MY_TOKEN");
        assert!(entry.values.is_empty());
        let two = r#"{"a":{"command":"x"},"b":{"command":"y"}}"#;
        assert_eq!(import(two).unwrap().len(), 2);
    }

    #[test]
    fn what_arco_cannot_keep_is_refused_by_name() {
        let wrong = |text: &str| import(text).unwrap_err();
        assert_eq!(wrong("not json"), Wrong::new("mcp.bad.json"));
        assert_eq!(wrong("{}"), Wrong::new("mcp.bad.jsonNone"));
        assert_eq!(
            wrong(r#"{"mcpServers":{"a":{"command":"x","cwd":"D:/"}}}"#),
            Wrong("mcp.bad.jsonField", "cwd".into())
        );
        assert_eq!(
            wrong(r#"{"a":{"url":"https://demo.test","headers":{"X-Key":"1"}}}"#),
            Wrong("mcp.bad.header", "X-Key".into())
        );
        assert_eq!(
            wrong(r#"{"a":{"type":"sse","url":"https://demo.test/sse"}}"#),
            Wrong::new("mcp.bad.sse")
        );
        assert_eq!(
            wrong(r#"{"a":{"command":"x","env":{"NODE_OPTIONS":"--require x"}}}"#),
            Wrong::new("mcp.bad.codeVariable")
        );
        assert_eq!(
            wrong(r#"{"a":{"url":"http://demo.test"}}"#),
            Wrong::new("mcp.bad.address")
        );
    }

    #[test]
    fn an_edit_keeps_the_name_and_the_variable_of_the_key() {
        let server = McpServer {
            name: "github".into(),
            enabled: true,
            url: "https://api.githubcopilot.com/mcp/".into(),
            bearer_env: "GITHUB_PERSONAL_ACCESS_TOKEN".into(),
            ..McpServer::default()
        };
        let mut editor = Editor::of(&server);
        assert_eq!(editor.kind, Kind::Address);
        assert_eq!(editor.entries().unwrap()[0].server, server);
        editor.token = " new ".into();
        let entry = editor.entries().unwrap().remove(0);
        assert_eq!(entry.server, server);
        assert_eq!(entry.values["GITHUB_PERSONAL_ACCESS_TOKEN"], "new");
        let mut editor = Editor {
            kind: Kind::Address,
            name: "my-server".into(),
            address: "https://demo.test/mcp".into(),
            ..Editor::default()
        };
        assert_eq!(editor.entries().unwrap()[0].server.bearer_env, "");
        editor.token = "key".into();
        assert_eq!(
            editor.entries().unwrap()[0].server.bearer_env,
            "MY_SERVER_TOKEN"
        );
    }
}
