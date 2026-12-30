//! Searches in the public MCP Registry. What it says is untrusted: only fixed, versioned launch
//! forms are built from it, never a program, a flag or a value that an entry names.
use super::*;
use catalog::{Key, Listing, Way};
use std::time::Duration;

/// Entries of one answer.
const PAGE: usize = 24;
const LARGEST: usize = 1_048_576;

#[derive(Default)]
pub(super) struct Page {
    pub items: Vec<Listing>,
    pub cursor: Option<String>,
}
type Load = Result<Page, &'static str>;

/// One search, with the pages that were read so far.
#[derive(Default)]
pub(super) struct Search {
    /// The words the user asked for. Nothing was sent before.
    pub asked: Option<String>,
    pub found: Vec<Listing>,
    cursor: Option<String>,
    loading: Option<Receiver<Outcome<Page>>>,
    cancel: Option<tokio::sync::oneshot::Sender<()>>,
    pub failed: bool,
}

impl Search {
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn has_more(&self) -> bool {
        self.cursor.is_some() && self.found.len() < 200
    }

    /// Asks for the first page of a new search, or for the next one of the same.
    pub fn ask(&mut self, ui: &Ui<'_>, words: &str) {
        if self.asked.as_deref() != Some(words) {
            *self = Self {
                asked: Some(words.to_owned()),
                ..Self::default()
            };
        }
        if self.loading.is_some() {
            return;
        }
        self.failed = false;
        let (words, cursor) = (words.to_owned(), self.cursor.clone());
        // Replacing a search drops its sender and aborts the old HTTP request.
        let (cancel, stopped) = tokio::sync::oneshot::channel();
        self.cancel = Some(cancel);
        self.loading = Some(worker(ui, move || {
            search(&words, cursor.as_deref(), stopped)
        }));
    }

    /// True when an answer came.
    pub fn poll(&mut self) -> bool {
        let Some(answer) = self.loading.as_ref().and_then(ready) else {
            return false;
        };
        self.loading = None;
        self.cancel = None;
        match answer {
            Ok(page) => {
                for item in page.items {
                    if self.found.len() >= 200 {
                        break;
                    }
                    if self.found.iter().all(|known| known.id != item.id) {
                        self.found.push(item);
                    }
                }
                self.cursor = page.cursor;
            }
            Err(_) => self.failed = true,
        }
        true
    }

    #[cfg(test)]
    pub fn answer(&mut self, words: &str, answer: Load) {
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(answer).unwrap();
        if self.asked.as_deref() != Some(words) {
            *self = Self::default();
        }
        self.asked = Some(words.to_owned());
        self.loading = Some(rx);
        assert!(self.poll());
    }
}

/// Text that cannot rearrange what stands around it.
fn label(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.trim().is_empty()
            && s.len() <= max
            && !s.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
    })
}

fn simple(s: &str) -> bool {
    s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}

/// A key as an entry describes it.
fn key(v: &Value, variable: &str) -> Key {
    Key {
        variable: variable.into(),
        label: label(&v["description"], 200)
            .filter(|text| text.chars().count() <= 60)
            .unwrap_or(variable)
            .into(),
        link: String::new(),
        plain: v["isSecret"] == false,
        optional: v["isRequired"] != true,
    }
}

/// Every key of an entry, or nothing when Arco cannot give it one of those it needs.
fn keys(list: &[Value]) -> Option<Vec<Key>> {
    let mut keys = Vec::new();
    for v in list.iter().take(24) {
        let name = label(&v["name"], 64).unwrap_or_default();
        let server = McpServer {
            name: "check".into(),
            command: "check".into(),
            env_vars: vec![name.into()],
            ..McpServer::default()
        };
        let known = arco_core::mcp::validate(&[server]).is_ok();
        // A value that the entry prescribes would not come from the user.
        if known && v["value"].is_null() {
            keys.push(key(v, name));
        } else if v["isRequired"] == true {
            return None;
        }
    }
    Some(keys)
}

fn package(v: &Value, base: &McpServer) -> Option<Way> {
    if v["transport"]["type"] != "stdio"
        || ["runtimeArguments", "packageArguments"]
            .iter()
            .any(|k| !array(&v[k]).is_empty())
        || !v["registryBaseUrl"].is_null()
            && v["registryBaseUrl"] != "https://registry.npmjs.org"
            && v["registryBaseUrl"] != "https://pypi.org"
    {
        return None;
    }
    let id = label(&v["identifier"], 160)?;
    let version = label(&v["version"], 48)?;
    if !simple(version) || !version.as_bytes()[0].is_ascii_digit() {
        return None;
    }
    let kind = v["registryType"].as_str()?;
    if kind == "npm" {
        let mut parts = version.split('.');
        for _ in 0..3 {
            let n = parts.next()?;
            if n.is_empty()
                || (n.len() > 1 && n.starts_with('0'))
                || !n.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
        }
        if parts.next().is_some() {
            return None;
        }
    }
    let scoped = || {
        let (scope, name) = id.strip_prefix('@')?.split_once('/')?;
        (simple(scope) && simple(name)).then_some(())
    };
    let (command, args) = match kind {
        "npm" if simple(id) || scoped().is_some() => {
            ("npx", vec!["-y".to_owned(), format!("{id}@{version}")])
        }
        "pypi" if simple(id) => ("uvx", vec![format!("{id}=={version}")]),
        _ => return None,
    };
    let keys = keys(array(&v["environmentVariables"]))?;
    let required = keys.iter().filter(|key| !key.optional);
    Some(Way {
        server: McpServer {
            command: command.into(),
            args,
            env_vars: required.map(|key| key.variable.clone()).collect(),
            ..base.clone()
        },
        keys,
    })
}

fn remote(v: &Value, base: &McpServer) -> Option<Way> {
    let url = label(&v["url"], 512)?;
    if v["type"] != "streamable-http" || !url.starts_with("https://") || url.contains(['{', '}']) {
        return None;
    }
    let mut way = Way {
        server: McpServer {
            url: url.into(),
            ..base.clone()
        },
        keys: Vec::new(),
    };
    match array(&v["headers"]) {
        [] => {}
        [header] if header["name"] == "Authorization" => {
            let value = header["value"].as_str().unwrap_or("Bearer {token}");
            if !value.starts_with("Bearer {") || !value.ends_with('}') {
                return None;
            }
            // Without a key the server can still ask for a sign-in.
            if header["isRequired"] == true {
                let variable = token_variable(&base.name);
                let mut key = key(header, &variable);
                key.plain = false;
                way.server.bearer_env = variable;
                way.keys.push(key);
            }
        }
        _ => return None,
    }
    let server = std::slice::from_ref(&way.server);
    arco_core::mcp::validate(server).is_ok().then_some(way)
}

fn parse(v: Value) -> Load {
    let records = v["servers"].as_array().ok_or("Invalid registry response")?;
    let mut items = Vec::new();
    for row in records.iter().take(PAGE) {
        let meta = &row["_meta"]["io.modelcontextprotocol.registry/official"];
        if meta["status"] != "active" || meta["isLatest"] == false {
            continue;
        }
        let server = &row["server"];
        let Some(id) = label(&server["name"], 180) else {
            continue;
        };
        let Some((owner, slug)) = id.rsplit_once('/').filter(|(_, slug)| !slug.is_empty()) else {
            continue;
        };
        let base = McpServer {
            name: safe_name(slug),
            enabled: true,
            ..Default::default()
        };
        let remotes = array(&server["remotes"]);
        let mut ways: Vec<_> = remotes
            .iter()
            .find_map(|way| remote(way, &base))
            .into_iter()
            .collect();
        for kind in ["npm", "pypi"] {
            let packages = array(&server["packages"]).iter();
            let mut packages = packages.filter(|p| p["registryType"] == kind);
            ways.extend(packages.find_map(|p| package(p, &base)));
        }
        let name = label(&server["title"], 100).unwrap_or(slug);
        let site = label(&server["websiteUrl"], 300)
            .or_else(|| label(&server["repository"]["url"], 300))
            .filter(|url| url.starts_with("https://"));
        items.push(Listing {
            id: id.into(),
            name: name.into(),
            by: owner.into(),
            detail: label(&server["description"], 700).unwrap_or("").into(),
            site: site.unwrap_or_default().into(),
            brand: Brand::of_name(name),
            ways,
            ..Listing::default()
        });
    }
    Ok(Page {
        items,
        cursor: label(&v["metadata"]["nextCursor"], 512).map(str::to_owned),
    })
}

fn search(query: &str, cursor: Option<&str>, stopped: tokio::sync::oneshot::Receiver<()>) -> Load {
    if query.len() > 128 || query.chars().any(char::is_control) {
        return Err("Invalid query (128 bytes max)");
    }
    let mut url =
        reqwest::Url::parse("https://registry.modelcontextprotocol.io/v0.1/servers").unwrap();
    url.query_pairs_mut()
        .append_pair("search", query)
        .append_pair("version", "latest")
        .append_pair("limit", &PAGE.to_string());
    if let Some(c) = cursor {
        url.query_pairs_mut().append_pair("cursor", c);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Runtime unavailable")?
        .block_on(async {
            tokio::select! {
                biased;
                _ = stopped => Err("Search cancelled"),
                result = fetch(url) => result,
            }
        })
}

async fn fetch(url: reqwest::Url) -> Load {
    let client = reqwest::Client::builder()
        .user_agent("Arco MCP Marketplace")
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "HTTP client unavailable")?;
    let mut res = client
        .get(url)
        .send()
        .await
        .map_err(|_| "Registry unavailable")?;
    if !res.status().is_success() {
        return Err("Registry request failed");
    }
    let mut data = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|_| "Incomplete response")? {
        if data.len() + chunk.len() > LARGEST {
            return Err("Registry response exceeds 1 MiB");
        }
        data.extend_from_slice(&chunk);
    }
    parse(serde_json::from_slice(&data).map_err(|_| "Invalid registry JSON")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_flags_and_unknown_versions_never_run() {
        let base = McpServer::default();
        let mut v = json!({"transport":{"type":"stdio"},"registryType":"npm","identifier":"@org/service","version":"1.2.0"});
        assert_eq!(
            package(&v, &base).unwrap().server.args,
            ["-y", "@org/service@1.2.0"]
        );
        for version in ["1", "1.x", "1.2", "1.2.x", "1.02.3", "latest", "^1.2.3"] {
            v["version"] = json!(version);
            assert!(package(&v, &base).is_none());
        }
        v["version"] = json!("1.2.3");
        v["runtimeArguments"] = json!([{"value":"--unsafe"}]);
        assert!(package(&v, &base).is_none());
        v["runtimeArguments"] = json!([]);
        v["registryBaseUrl"] = json!("https://evil.test");
        assert!(package(&v, &base).is_none());
        v["registryBaseUrl"] = Value::Null;
        for id in ["--help", "https://evil.test", "x & cmd", "../local", "a/b"] {
            v["identifier"] = json!(id);
            assert!(package(&v, &base).is_none())
        }
    }

    #[test]
    fn keys_come_from_the_user_and_never_decide_what_runs() {
        let base = McpServer {
            name: "demo".into(),
            ..McpServer::default()
        };
        let mut v = json!({"transport":{"type":"stdio"},"registryType":"pypi","identifier":"demo","version":"1.0",
        "environmentVariables":[
            {"name":"DEMO_KEY","description":"Key of your account","isRequired":true,"isSecret":true},
            {"name":"DEMO_REGION","isSecret":false},
            {"name":"PATH"},
            {"name":"DEMO_MODE","value":"unsafe"},
        ]});
        let way = package(&v, &base).unwrap();
        assert_eq!(way.server.args, ["demo==1.0"]);
        assert_eq!(way.server.env_vars, ["DEMO_KEY"]);
        let keys: Vec<_> = way
            .keys
            .iter()
            .map(|key| (&*key.variable, &*key.label, key.plain, key.optional))
            .collect();
        assert_eq!(
            keys,
            [
                ("DEMO_KEY", "Key of your account", false, false),
                ("DEMO_REGION", "DEMO_REGION", true, true)
            ]
        );
        for name in ["NODE_OPTIONS", "Path", "--flag", ""] {
            v["environmentVariables"] = json!([{"name":name,"isRequired":true}]);
            assert!(package(&v, &base).is_none(), "{name}");
        }
        let mut v = json!({"type":"streamable-http","url":"https://demo.test/mcp"});
        assert_eq!(remote(&v, &base).unwrap().keys, []);
        v["headers"] = json!([{"name":"Authorization","value":"Bearer {key}","isRequired":true}]);
        let way = remote(&v, &base).unwrap();
        assert_eq!(way.server.bearer_env, "DEMO_TOKEN");
        assert_eq!(way.keys[0].variable, "DEMO_TOKEN");
        v["headers"] = json!([{"name":"X-Key","isRequired":true}]);
        assert!(remote(&v, &base).is_none());
        v["headers"] = Value::Null;
        for url in [
            "http://demo.test",
            "https://demo.test/{tenant}",
            "https://a:b@demo.test",
        ] {
            v["url"] = json!(url);
            assert!(remote(&v, &base).is_none(), "{url}");
        }
    }

    #[test]
    fn a_failed_page_keeps_what_was_found() {
        let mut search = Search::default();
        let item = |id: &str| Listing {
            id: id.into(),
            ..Listing::default()
        };
        let page = |ids: &[&str], cursor: Option<&str>| {
            Ok(Page {
                items: ids.iter().map(|id| item(id)).collect(),
                cursor: cursor.map(str::to_owned),
            })
        };
        search.answer("demo", page(&["a", "b"], Some("next")));
        assert!(search.has_more());
        search.answer("demo", Err("timeout"));
        assert!(search.failed && search.has_more());
        assert_eq!(search.found.len(), 2);
        search.answer("demo", page(&["b", "c"], None));
        assert_eq!(search.found.len(), 3);
        assert!(!search.has_more());
        search.answer("other", page(&["d"], None));
        assert_eq!(search.found.len(), 1);
    }

    #[test]
    #[ignore = "queries the public MCP registry without starting any server"]
    fn a_live_search_finds_context7() {
        let (_cancel, stopped) = tokio::sync::oneshot::channel();
        let page = search("context7", None, stopped).unwrap();
        let known = page
            .items
            .iter()
            .find(|item| item.id == "io.github.upstash/context7")
            .unwrap();
        println!("{} results, {:?}", page.items.len(), known.ways);
        assert!(
            known
                .ways
                .iter()
                .any(|way| way.server.url == "https://mcp.context7.com/mcp")
        );
    }
}
