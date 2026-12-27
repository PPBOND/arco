//! Keys of MCP servers. The settings name only the variable that a server reads. A key that the
//! user gives to Arco is kept with its other keys, and goes into the environment of the agents
//! that use the server.
//!
//! It has a name of Arco's own there. Several servers can read a variable of the same name, and an
//! agent reads some itself: `ANTHROPIC_API_KEY` decides which account Claude Code uses. Only a
//! program that Codex starts cannot get a variable under another name than Codex has it.
use super::*;
use crate::service_keys::{Keys, ServiceKeys};
use arco_proto::rpc::{McpKeysParams, Settings};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fmt,
    path::Path,
};

pub const MAX_KEY: usize = 4096;

/// The variables that a server reads.
pub fn variables(server: &McpServer) -> impl Iterator<Item = &String> {
    let bearer = (!server.bearer_env.is_empty()).then_some(&server.bearer_env);
    server.env_vars.iter().chain(bearer)
}

pub(crate) fn owner(server: &str) -> String {
    format!("mcp/{}", server.to_ascii_lowercase())
}

/// The key that the user gave to Arco. `data` is Arco's own folder.
#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) fn stored_key(data: &Path, server: &str, variable: &str) -> Option<String> {
    if data.as_os_str().is_empty() {
        return None;
    }
    ServiceKeys::in_folder(data).get(&owner(server), variable)
}

/// What an agent is started with to give its servers their keys: arguments and variables.
pub(crate) fn launch(
    servers: &[McpServer],
    claude: bool,
    data: &Path,
) -> (Vec<String>, Vec<(OsString, OsString)>) {
    let given = Given::new(servers, claude, data);
    (launch_args(servers, claude, &given), given.env)
}

/// Where an agent finds the variables of its servers.
#[derive(Default)]
pub(crate) struct Given {
    /// Their names in its environment, by server and variable. All others keep their own. Without
    /// a name the server does not get the variable.
    names: BTreeMap<(String, String), Option<String>>,
    env: Vec<(OsString, OsString)>,
}

impl Given {
    fn new(servers: &[McpServer], claude: bool, data: &Path) -> Self {
        let mut given = Self::default();
        if data.as_os_str().is_empty() || !have_variables(servers) {
            return given;
        }
        let keys = ServiceKeys::in_folder(data).read().unwrap_or_default();
        let clashes = if claude {
            Vec::new()
        } else {
            clashes(servers, &keys)
        };
        for server in servers.iter().filter(|server| server.enabled) {
            let shared = !claude && server.url.is_empty();
            for variable in variables(server) {
                let clash = |clash: &Clash<'_>| folded(clash.variable) == folded(variable);
                let name = if shared && clashes.iter().any(clash) {
                    None
                } else if let Some(key) = keys.get(&owner(&server.name), variable) {
                    let name = if shared {
                        variable.clone()
                    } else {
                        own_name(&server.name, variable)
                    };
                    given.env.push((name.clone().into(), key.into()));
                    Some(name)
                } else {
                    continue;
                };
                let place = (server.name.clone(), variable.clone());
                given.names.insert(place, name);
            }
        }
        given
    }

    /// The name that a variable of this server has for the agent.
    pub fn name<'a>(&'a self, server: &McpServer, variable: &'a str) -> Option<&'a str> {
        let place = (server.name.clone(), variable.to_owned());
        match self.names.get(&place) {
            Some(name) => name.as_deref(),
            None => Some(variable),
        }
    }

    /// A part of a server's configuration in which Claude Code replaces `${NAME}` and
    /// `${NAME:-default}`, with the names that it knows.
    pub fn refer(&self, server: &McpServer, text: &str) -> String {
        let mut out = String::new();
        let mut rest = text;
        while let Some((before, reference)) = rest.split_once("${") {
            let Some(end) = reference.find('}') else {
                break;
            };
            let (reference, after) = reference.split_at(end);
            let (name, default) = reference.split_at(reference.find(":-").unwrap_or(end));
            let variable = variables(server).find(|known| folded(known) == folded(name));
            let known = variable.and_then(|variable| self.name(server, variable));
            out.extend([before, "${", known.unwrap_or(name), default]);
            rest = after;
        }
        out + rest
    }
}

fn have_variables(servers: &[McpServer]) -> bool {
    let mut servers = servers.iter().filter(|server| server.enabled);
    servers.any(|server| variables(server).next().is_some())
}

/// Arco's name for a variable of a server. No two servers share one, because `_` and `-` in their
/// names stay apart and nothing else in a name has two of `_` in a row.
fn own_name(server: &str, variable: &str) -> String {
    let server = server.replace('_', "_1").replace('-', "_0");
    format!("ARCO_MCP_{}__{variable}", server.to_ascii_uppercase())
}

/// Windows does not tell the case of a variable's name apart.
fn folded(variable: &str) -> Cow<'_, str> {
    if cfg!(windows) {
        variable.to_ascii_uppercase().into()
    } else {
        variable.into()
    }
}

/// A variable for which a program that Codex starts cannot get its own key.
#[derive(Debug, PartialEq, Eq)]
struct Clash<'a> {
    variable: &'a str,
    server: &'a str,
    /// Another server that does not have the same key. Without one it is Codex that reads it.
    other: Option<&'a str>,
}

impl fmt::Display for Clash<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (variable, server) = (self.variable, self.server);
        match self.other {
            Some(other) => write!(
                out,
                "Codex passes one value of {variable} to all its MCP servers, but \"{server}\" and \"{other}\" do not have the same key. Switch one of them off. To use both, enter the same key for each while only one of them is on."
            ),
            None => write!(
                out,
                "Codex reads {variable} itself, so Arco cannot give the MCP server \"{server}\" a key for it."
            ),
        }
    }
}

/// `env_vars` of Codex names variables of its own environment, which all its programs share.
fn clashes<'a>(servers: &'a [McpServer], keys: &Keys) -> Vec<Clash<'a>> {
    let mut read = Vec::new();
    for server in servers {
        if server.enabled && server.url.is_empty() {
            let owner = owner(&server.name);
            let own = server.env_vars.iter();
            read.extend(own.map(|name| (name.as_str(), &*server.name, keys.get(&owner, name))));
        }
    }
    let mut found = Vec::new();
    for (at, (variable, server, key)) in read.iter().enumerate() {
        let name = folded(variable);
        if key.is_some() && name.starts_with("CODEX_") {
            found.push(Clash {
                variable,
                server,
                other: None,
            });
        }
        for (_, other, _) in (read[at + 1..].iter())
            .filter(|(variable, _, other)| folded(variable) == name && other != key)
        {
            found.push(Clash {
                variable,
                server: server.min(other),
                other: Some(server.max(other)),
            });
        }
    }
    found
}

/// The agents that run on Codex, with their servers.
fn codex_servers(settings: &Settings) -> impl Iterator<Item = (&String, &[McpServer])> {
    let agents = settings.agents.iter();
    agents
        .filter(|(id, _)| crate::history::is_codex(id))
        .map(|(id, agent)| (id, agent.mcp_servers.as_deref().unwrap_or_default()))
}

/// Refuses a change that leaves a server without its own key. What clashed before may stay, so that
/// the user can put one thing right after the other.
pub(crate) fn check_clashes(
    (old, old_keys): (&Settings, &Keys),
    (new, new_keys): (&Settings, &Keys),
) -> Result<(), String> {
    for (id, servers) in codex_servers(new) {
        let before = codex_servers(old).find(|(known, _)| *known == id);
        let before = before.map_or(Vec::new(), |(_, servers)| clashes(servers, old_keys));
        let mut found = clashes(servers, new_keys).into_iter();
        if let Some(clash) = found.find(|clash| !before.contains(clash)) {
            return Err(clash.to_string());
        }
    }
    Ok(())
}

/// Which keys agents start without, in words for the log. Earlier versions saved servers that clash.
pub(crate) fn left_out(settings: &Settings, data: &Path) -> Vec<String> {
    let mut agents = codex_servers(settings).filter(|(_, servers)| have_variables(servers));
    let Some(first) = agents.next() else {
        return Vec::new();
    };
    let keys = ServiceKeys::in_folder(data).read().unwrap_or_default();
    let agents = std::iter::once(first).chain(agents);
    let clashes = agents.flat_map(|(id, servers)| {
        let clashes = clashes(servers, &keys).into_iter();
        clashes.map(move |clash| format!("{id} starts without a key: {clash}"))
    });
    clashes.collect()
}

fn all_servers(settings: &Settings) -> impl Iterator<Item = &McpServer> {
    let agents = settings.agents.values();
    agents.flat_map(|agent| agent.mcp_servers.iter().flatten())
}

/// Whether an agent has this server. The keys under its name are for no other.
#[cfg(all(feature = "claude", feature = "codex"))]
pub(crate) fn is_kept(settings: &Settings, server: &McpServer) -> bool {
    all_servers(settings).any(|known| {
        known.name.eq_ignore_ascii_case(&server.name)
            && (&known.command, &known.args, &known.url)
                == (&server.command, &server.args, &server.url)
    })
}

/// The owners of keys whose server no agent has any more. One that is switched off is still there.
pub(crate) fn gone(old: &Settings, new: &Settings) -> BTreeSet<String> {
    let owners = |settings| -> BTreeSet<String> {
        let servers = all_servers(settings);
        servers.map(|server| owner(&server.name)).collect()
    };
    &owners(old) - &owners(new)
}

pub(crate) fn check_keys(params: &McpKeysParams) -> Result<(), &'static str> {
    // A server that reads these variables has to be one that Arco takes.
    validate(&[McpServer {
        name: params.server.clone(),
        command: "server".into(),
        env_vars: params.keys.keys().cloned().collect(),
        ..McpServer::default()
    }])
    .map_err(Invalid::message)?;
    let plain = |key: &String| key.len() <= MAX_KEY && !key.trim().contains(char::is_control);
    if params.keys.values().all(plain) {
        Ok(())
    } else {
        Err("Paste the whole key and nothing else")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(name: &str, variables: &[&str]) -> McpServer {
        McpServer {
            name: name.into(),
            command: "npx".into(),
            env_vars: variables.iter().map(|name| (*name).into()).collect(),
            enabled: true,
            ..McpServer::default()
        }
    }

    fn service(name: &str, variable: &str) -> McpServer {
        McpServer {
            name: name.into(),
            url: format!("https://{}.example.com/mcp", name.to_lowercase()),
            bearer_env: variable.into(),
            enabled: true,
            ..McpServer::default()
        }
    }

    /// A folder of Arco that has these keys, each with its server and its variable.
    fn stored(keys: &[(&str, &str, &str)]) -> tempfile::TempDir {
        let data = tempfile::tempdir().unwrap();
        let file = ServiceKeys::in_folder(data.path());
        for (server, variable, key) in keys {
            file.set(&owner(server), variable, Some(key)).unwrap();
        }
        data
    }

    /// What Claude Code has its servers started with, once it has replaced the references.
    fn claude(servers: &[McpServer], data: &Path) -> Value {
        fn expand(value: &mut Value, env: &BTreeMap<String, String>) {
            match value {
                Value::String(text) => {
                    let reference = regex::Regex::new(r"\$\{([^}]+?)(?::-([^}]*))?\}").unwrap();
                    let read = reference.replace_all(text, |found: &regex::Captures<'_>| {
                        let value = env.get(&found[1]).map(String::as_str);
                        let default = found.get(2).map(|default| default.as_str());
                        value.or(default).unwrap_or(&found[0]).to_owned()
                    });
                    *text = read.into_owned();
                }
                Value::Array(list) => list.iter_mut().for_each(|value| expand(value, env)),
                Value::Object(map) => map.values_mut().for_each(|value| expand(value, env)),
                _ => {}
            }
        }
        let (args, env) = launch(servers, true, data);
        let env = env.into_iter().map(|(name, key)| {
            let [name, key] = [name, key].map(|text| text.into_string().unwrap());
            (name, key)
        });
        let mut servers: Value = serde_json::from_str(&args[1]).unwrap();
        expand(&mut servers, &env.collect());
        servers["mcpServers"].take()
    }

    #[test]
    fn agents_get_the_keys_of_the_servers_they_use() {
        let data = stored(&[
            ("GitHub", "GITHUB_TOKEN", "one"),
            ("maps", "MAPS_KEY", "two"),
            ("off", "OFF_KEY", "three"),
        ]);
        let servers = [
            program("maps", &["MAPS_KEY", "FROM_THE_SYSTEM"]),
            McpServer {
                enabled: false,
                ..program("off", &["OFF_KEY"])
            },
            service("github", "GITHUB_TOKEN"),
        ];
        let own = "ARCO_MCP_GITHUB__GITHUB_TOKEN";
        for (claude, maps) in [(true, "ARCO_MCP_MAPS__MAPS_KEY"), (false, "MAPS_KEY")] {
            let (_, given) = launch(&servers, claude, data.path());
            let expected = [(maps.into(), "two".into()), (own.into(), "one".into())];
            assert_eq!(given, expected);
            assert!(launch(&servers, claude, Path::new("")).1.is_empty());
        }
        let file = std::fs::read_to_string(data.path().join("service-keys.json")).unwrap();
        assert!(cfg!(not(windows)) || !file.contains("\"one\""), "{file}");
    }

    #[test]
    fn servers_that_read_one_variable_each_get_their_own_key() {
        let names = ["first", "second", "a-b", "a_b", "a--b", "a_0b"];
        let keys = names.map(|name| (name, "API_KEY", name));
        let data = stored(&keys);
        let mut servers: Vec<_> = names
            .iter()
            .map(|name| program(name, &["API_KEY"]))
            .collect();
        servers.push(program("system", &["API_KEY"]));
        let read = claude(&servers, data.path());
        for name in names {
            assert_eq!(read[name]["env"], json!({"API_KEY": name}));
        }
        // One that has no key in Arco reads the system's, as if the others were not there.
        assert_eq!(read["system"]["env"], json!({"API_KEY": "${API_KEY}"}));

        let servers = names.map(|name| service(name, "API_KEY"));
        let read = claude(&servers, data.path());
        for name in names {
            let sent = format!("Bearer {name}");
            assert_eq!(read[name]["headers"]["Authorization"], sent);
        }
        #[cfg(feature = "codex")]
        {
            let (args, env) = launch(&servers, false, data.path());
            let env: BTreeMap<_, _> = env.into_iter().collect();
            let configs = args.chunks(2).map(|pair| &pair[1]);
            for (name, config) in names.iter().zip(configs) {
                let config = config.parse::<toml_edit::DocumentMut>().unwrap();
                let variable = config["mcp_servers"][name]["bearer_token_env_var"].as_str();
                assert_eq!(env[std::ffi::OsStr::new(variable.unwrap())], **name);
            }
        }
    }

    /// Claude Code prefers `ANTHROPIC_API_KEY` to the account that the user signed in to.
    #[test]
    fn a_key_never_takes_the_place_of_one_that_the_agent_reads() {
        for variable in ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"] {
            let data = stored(&[("gateway", variable, "key")]);
            for server in [
                program("gateway", &[variable]),
                service("gateway", variable),
            ] {
                let (_, env) = launch(std::slice::from_ref(&server), true, data.path());
                let names: Vec<_> = env.iter().map(|(name, _)| name.to_str().unwrap()).collect();
                assert_eq!(names, [format!("ARCO_MCP_GATEWAY__{variable}")]);
                let read = claude(&[server], data.path()).to_string();
                assert!(read.contains("key\""), "{read}");
            }
        }
    }

    #[test]
    fn references_in_a_command_find_the_key() {
        let mut server = program("remote", &["API_KEY"]);
        server.command = "${RUNNER:-npx}".into();
        let args = [
            "mcp-remote",
            "Authorization: Bearer ${API_KEY}",
            "${API_KEY:-none}${OTHER:-${API_KEY}",
            "${OTHER} ${API_KEY",
        ];
        server.args = args.map(Into::into).to_vec();
        let data = stored(&[("remote", "API_KEY", "one")]);
        let read = claude(&[server.clone()], data.path());
        assert_eq!(read["remote"]["command"], "npx");
        let expected = [
            "mcp-remote",
            "Authorization: Bearer one",
            "one${API_KEY",
            "${OTHER} ${API_KEY",
        ];
        assert_eq!(read["remote"]["args"], json!(expected));
        // Without a key in Arco nothing is written in another way.
        let (written, _) = launch(&[server], true, stored(&[]).path());
        let written: Value = serde_json::from_str(&written[1]).unwrap();
        assert_eq!(written["mcpServers"]["remote"]["args"], json!(args));

        let mut server = service("remote", "API_KEY");
        server.url = "https://example.com/${API_KEY}/mcp".into();
        validate(std::slice::from_ref(&server)).unwrap();
        let read = claude(&[server], data.path());
        assert_eq!(read["remote"]["url"], "https://example.com/one/mcp");
    }

    #[cfg(feature = "codex")]
    #[test]
    fn programs_of_codex_go_without_a_key_that_is_not_the_same_for_all() {
        let data = stored(&[
            ("one", "API_KEY", "1"),
            ("two", "API_KEY", "2"),
            ("two", "OTHER", "3"),
            ("same", "API_KEY", "1"),
            ("codex", "CODEX_HOME", "4"),
        ]);
        let keys = ServiceKeys::in_folder(data.path()).read().unwrap();
        let one = program("one", &["API_KEY"]);
        let two = program("two", &["API_KEY", "OTHER"]);
        let off = McpServer {
            enabled: false,
            ..two.clone()
        };
        let none = program("none", &["API_KEY"]);
        let codex = program("codex", &["CODEX_HOME"]);
        let home = program("none", &["CODEX_HOME"]);
        for (servers, found) in [
            (&[one.clone(), program("same", &["API_KEY"])], 0),
            (&[one.clone(), off], 0),
            (&[one.clone(), service("two", "API_KEY")], 0),
            (&[none.clone(), program("other", &["API_KEY"])], 0),
            (&[one.clone(), home.clone()], 0),
            (&[one.clone(), two.clone()], 1),
            // Windows has one variable for both spellings.
            (
                &[one.clone(), program("none", &["Api_Key"])],
                usize::from(cfg!(windows)),
            ),
            (&[none, one.clone()], 1),
            (&[one.clone(), codex.clone()], 1),
            // Codex reads it, and another server does.
            (&[home, codex.clone()], 2),
        ] {
            assert_eq!(clashes(servers, &keys).len(), found, "{servers:?}");
        }
        let (args, env) = launch(&[one, two, codex], false, data.path());
        assert_eq!(env, [("OTHER".into(), "3".into())]);
        for (at, (server, passed)) in [("one", &[][..]), ("two", &["OTHER"]), ("codex", &[])]
            .into_iter()
            .enumerate()
        {
            let config = &args[at * 2 + 1];
            let config = config.parse::<toml_edit::DocumentMut>().unwrap();
            let names = config["mcp_servers"][server]["env_vars"].as_array();
            let names: Vec<_> = names
                .unwrap()
                .iter()
                .filter_map(|name| name.as_str())
                .collect();
            assert_eq!(names, passed);
        }
    }

    #[test]
    fn a_key_has_a_plain_name_and_no_line_breaks() {
        let check = |server: &str, name: &str, key: &str| {
            check_keys(&McpKeysParams {
                server: server.into(),
                keys: [(name.to_owned(), key.to_owned())].into(),
            })
        };
        assert!(check("github", "GITHUB_TOKEN", " abc\n").is_ok());
        assert!(check("github", "GITHUB_TOKEN", "").is_ok());
        assert!(check("github", "GITHUB_TOKEN", "a\nb").is_err());
        assert!(check("git hub", "GITHUB_TOKEN", "abc").is_err());
        // These decide what a program runs, whoever asks for them.
        for name in ["NODE_OPTIONS", "Path", "LD_PRELOAD", "https_proxy", "1KEY"] {
            assert!(check("github", name, "abc").is_err(), "{name}");
        }
    }
}
