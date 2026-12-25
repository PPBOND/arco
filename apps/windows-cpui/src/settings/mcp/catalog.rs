//! The servers that Arco knows. `assets/mcp-catalog.json` says who makes each one, how to reach
//! it and which keys it reads. Its versions are fixed, so what runs is what was looked at.
use super::*;
use std::collections::HashMap;

const FILE: &str = include_str!("../../../assets/mcp-catalog.json");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Group {
    Dev,
    Docs,
    Data,
    Work,
    Design,
    Cloud,
    Local,
}

impl Group {
    pub const ALL: [Self; 7] = [
        Self::Dev,
        Self::Docs,
        Self::Data,
        Self::Work,
        Self::Design,
        Self::Cloud,
        Self::Local,
    ];

    pub fn title(self) -> &'static str {
        assets::t(match self {
            Self::Dev => "mcp.group.dev",
            Self::Docs => "mcp.group.docs",
            Self::Data => "mcp.group.data",
            Self::Work => "mcp.group.work",
            Self::Design => "mcp.group.design",
            Self::Cloud => "mcp.group.cloud",
            Self::Local => "mcp.group.local",
        })
    }
}

/// A server that can be added, from this catalogue or from the public registry.
#[derive(Clone, Debug, Default)]
pub(super) struct Listing {
    /// Names its page.
    pub id: String,
    pub name: String,
    pub by: String,
    pub detail: String,
    pub site: String,
    pub group: Option<Group>,
    /// Shown first.
    pub top: bool,
    /// Whoever runs the service or program also publishes this server.
    pub official: bool,
    pub sign_in: bool,
    pub brand: Brand,
    /// How to connect to it. Empty when Arco has no safe way.
    pub ways: Vec<Way>,
    /// What a search looks through, in lower case.
    pub words: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Way {
    pub server: McpServer,
    pub keys: Vec<Key>,
}

/// A value that a server reads from a variable.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Key {
    pub variable: String,
    pub label: String,
    /// Where the user gets one.
    pub link: String,
    /// An address or an ID, which nobody has to hide.
    pub plain: bool,
    pub optional: bool,
}

#[derive(Deserialize)]
struct File {
    #[serde(borrow)]
    marks: HashMap<&'static str, Mark>,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
struct Mark {
    color: &'static str,
    path: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: &'static str,
    name: &'static str,
    group: Group,
    by: &'static str,
    zh: &'static str,
    en: &'static str,
    site: &'static str,
    #[serde(default)]
    top: bool,
    #[serde(default)]
    official: bool,
    #[serde(default)]
    url: &'static str,
    #[serde(default)]
    npm: &'static str,
    #[serde(default)]
    pypi: &'static str,
    #[serde(default)]
    args: Vec<&'static str>,
    #[serde(default)]
    sign_in: bool,
    #[serde(default)]
    keys: Vec<EntryKey>,
    mark: Option<&'static str>,
    color: Option<&'static str>,
}

#[derive(Deserialize)]
struct EntryKey {
    name: &'static str,
    zh: &'static str,
    en: &'static str,
    link: &'static str,
    #[serde(default)]
    plain: bool,
    #[serde(default)]
    bearer: bool,
}

impl Entry {
    fn listing(self, marks: &HashMap<&'static str, Mark>, zh: bool) -> Listing {
        let mark = self.mark.and_then(|name| marks.get(name));
        let color = mark.map(|mark| mark.color).or(self.color);
        let color = color.and_then(|hex| u32::from_str_radix(hex, 16).ok());
        let mut server = McpServer {
            name: self.id.into(),
            enabled: true,
            url: self.url.into(),
            ..McpServer::default()
        };
        // npx asks before it fetches a package, and nobody is there to answer.
        let (command, package) = match (self.npm, self.pypi) {
            ("", "") => ("", Vec::new()),
            ("", package) => ("uvx", vec![package]),
            (package, _) => ("npx", vec!["-y", package]),
        };
        server.command = command.into();
        let args = package.into_iter().chain(self.args);
        server.args = args.map(str::to_owned).collect();
        for key in &self.keys {
            if key.bearer {
                server.bearer_env = key.name.into();
            } else {
                server.env_vars.push(key.name.into());
            }
        }
        let keys = self.keys.iter().map(|key| Key {
            variable: key.name.into(),
            label: if zh { key.zh } else { key.en }.into(),
            link: key.link.into(),
            plain: key.plain,
            optional: false,
        });
        let words = [self.name, self.id, self.by, self.zh, self.en].join("\n");
        Listing {
            id: self.id.into(),
            name: self.name.into(),
            by: self.by.into(),
            detail: if zh { self.zh } else { self.en }.into(),
            site: self.site.into(),
            group: Some(self.group),
            top: self.top,
            official: self.official,
            sign_in: self.sign_in,
            brand: Brand {
                color: color.unwrap_or_default(),
                mark: mark.map(|mark| mark.path),
                initials: logo::initials(self.name),
            },
            ways: vec![Way {
                keys: keys.collect(),
                server,
            }],
            words: words.to_lowercase(),
        }
    }
}

pub(super) fn listings(zh: bool) -> Vec<Listing> {
    let file: File = serde_json::from_str(FILE).expect("bundled MCP catalogue");
    let File { marks, entries } = file;
    let entries = entries.into_iter();
    entries.map(|entry| entry.listing(&marks, zh)).collect()
}

/// The package without its version, from the arguments that start it.
fn package(server: &McpServer) -> Option<&str> {
    if !matches!(program(&server.command), "npx" | "uvx") {
        return None;
    }
    let mut args = server.args.iter().map(String::as_str);
    let spec = args.find(|arg| !arg.starts_with('-'))?;
    let spec = spec.split("==").next().unwrap_or(spec);
    // The first character is the `@` of an npm scope.
    let version = spec.char_indices().skip(1).find(|(_, c)| *c == '@');
    Some(version.map_or(spec, |(at, _)| &spec[..at]))
}

/// The name of a program, however it is written.
pub(super) fn program(command: &str) -> &str {
    let file = command.rsplit(['/', '\\']).next().unwrap_or(command);
    let end = [".exe", ".cmd", ".bat"].into_iter().find(|end| {
        let at = file.len().wrapping_sub(end.len());
        file.get(at..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(end))
    });
    end.map_or(file, |end| &file[..file.len() - end.len()])
}

/// Whether two entries mean the same server, whatever its name, its version and its keys are.
pub(super) fn matches(known: &McpServer, server: &McpServer) -> bool {
    if known.url.is_empty() != server.url.is_empty() {
        return false;
    }
    if !known.url.is_empty() {
        return known.url.trim_end_matches('/') == server.url.trim_end_matches('/');
    }
    match (package(known), package(server)) {
        (Some(known), Some(server)) => known == server,
        _ => known.command == server.command && known.args == server.args,
    }
}

pub(super) fn find(listings: &[Listing], server: &McpServer) -> Option<usize> {
    let same = |listing: &Listing| listing.ways.iter().any(|way| matches(&way.server, server));
    listings.iter().position(same)
}

impl Listing {
    /// How well the words of a search fit, the best first. All of them have to be there.
    pub fn rank(&self, words: &str) -> Option<u8> {
        if !words
            .split_whitespace()
            .all(|word| self.words.contains(word))
        {
            return None;
        }
        let name = self.name.to_lowercase();
        Some(match () {
            () if name.starts_with(words) || self.id.starts_with(words) => 0,
            () if name.contains(words) => 1,
            () => 2,
        })
    }
}

/// The connector of an archive of development sessions that another program sets up on this
/// computer. It is offered only where it exists.
pub(super) fn connector_listing(server: McpServer, zh: bool) -> Listing {
    let detail = if zh {
        "使用已安装的连接器，通过现有 SSH 隧道访问项目记忆"
    } else {
        "Project memory through the installed connector and its SSH tunnel"
    };
    Listing {
        id: server.name.clone(),
        name: "Hindsight · VM".into(),
        by: "DevSessionArchive".into(),
        detail: detail.into(),
        group: Some(Group::Local),
        official: true,
        brand: Brand {
            color: 0x6d5ae6,
            mark: None,
            initials: "H".into(),
        },
        words: "hindsight vm devsessionarchive 记忆 memory".into(),
        ways: vec![Way {
            server,
            keys: Vec::new(),
        }],
        ..Listing::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entry_can_be_added_and_drawn() {
        let listings = listings(true);
        assert!(listings.len() > 80, "{}", listings.len());
        let mut ids = std::collections::HashSet::new();
        for listing in &listings {
            let id = &listing.id;
            assert!(ids.insert(id), "{id}");
            assert!(!listing.detail.is_empty() && !listing.by.is_empty(), "{id}");
            assert!(listing.site.starts_with("https://"), "{id}");
            assert!(
                listing.brand.color != 0 || listing.brand.mark.is_some(),
                "{id}"
            );
            let [way] = &listing.ways[..] else {
                panic!("{id}")
            };
            let server = std::slice::from_ref(&way.server);
            assert_eq!(arco_core::mcp::validate(server), Ok(()), "{id}");
            for key in &way.keys {
                let links = key.link.is_empty() || key.link.starts_with("https://");
                assert!(links && !key.label.is_empty(), "{id}");
            }
            // The version is a part of the package, so another day does not run another program.
            if !way.server.command.is_empty() {
                let package = &way.server.args[usize::from(way.server.command == "npx")];
                let version = package.rsplit('@').next().unwrap();
                assert!(version.starts_with(|c: char| c.is_ascii_digit()), "{id}");
            }
            assert_eq!(find(&listings, &way.server), Some(ids.len() - 1), "{id}");
            logo::square(&listing.brand, 48);
        }
        for group in Group::ALL {
            let of_group = |listing: &&Listing| listing.group == Some(group);
            assert!(listings.iter().filter(of_group).count() >= 6, "{group:?}");
        }
    }

    #[test]
    fn a_server_is_recognised_by_its_address_or_package() {
        let listings = listings(false);
        let known = |server: McpServer| find(&listings, &server).map(|at| &*listings[at].id);
        let command = |command: &str, args: &[&str]| McpServer {
            command: command.into(),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            ..McpServer::default()
        };
        let playwright = Some("playwright");
        assert_eq!(known(command("npx", &["@playwright/mcp"])), playwright);
        assert_eq!(
            known(command("npx", &["-y", "@playwright/mcp@latest"])),
            playwright
        );
        assert_eq!(
            known(command(
                "C:\\node\\npx.cmd",
                &["-y", "@playwright/mcp@0.0.1", "--headless"]
            )),
            playwright
        );
        assert_eq!(
            known(command("uvx", &["mcp-server-fetch==1.0"])),
            Some("fetch")
        );
        assert_eq!(known(command("node", &["@playwright/mcp"])), None);
        let url = "https://mcp.linear.app/mcp/".to_owned();
        let linear = McpServer {
            url,
            ..McpServer::default()
        };
        assert_eq!(known(linear), Some("linear"));
        assert_eq!(program("C:\\Program Files\\nodejs\\NPX.CMD"), "NPX");
        assert_eq!(program("uvx"), "uvx");
        assert_eq!(program("名.exe"), "名");
    }

    #[test]
    fn a_search_finds_all_words_and_puts_names_first() {
        let listings = listings(true);
        let found = |words: &str| {
            let mut found: Vec<_> = listings
                .iter()
                .filter_map(|listing| Some((listing.rank(words)?, &*listing.id)))
                .collect();
            found.sort_by_key(|(rank, _)| *rank);
            found.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        };
        assert_eq!(found("github")[0], "github");
        assert!(found("数据库").contains(&"supabase"));
        assert!(found("postgres 查询").contains(&"postgres"));
        assert!(found("no such server").is_empty());
    }
}
