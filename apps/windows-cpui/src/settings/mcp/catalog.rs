//! Registry metadata is untrusted. Only construct fixed, versioned launch forms.
//! Never accept a remote executable, raw runtime flags or arbitrary environment names.
use super::*;
use std::time::Duration;

pub(super) struct Listing {
    pub name: String,
    pub source: String,
    pub detail: String,
    pub options: Vec<McpServer>,
}
#[derive(Default)]
pub(super) struct Page {
    pub items: Vec<Listing>,
    pub cursor: Option<String>,
}
type Load = Result<Page, &'static str>;

pub(super) fn connector() -> Option<McpServer> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("DevSessionArchive/connect");
    let script = root.join("connect.py");
    let interpreter = root.join("python.path");
    if !script.is_file() || std::fs::metadata(&interpreter).ok()?.len() > 2048 {
        return None;
    }
    let command = std::fs::read_to_string(interpreter).ok()?.trim().to_owned();
    let exe = std::path::Path::new(&command);
    if !exe.is_absolute() || !exe.is_file() || !exe.file_name()?.eq_ignore_ascii_case("python.exe")
    {
        return None;
    }
    Some(McpServer {
        name: "hindsight-vm".into(),
        command,
        args: vec!["-I".into(), "-B".into(), script.to_str()?.into()],
        enabled: true,
        ..Default::default()
    })
}

pub(super) fn featured(zh: bool) -> Page {
    let mut items = Vec::new();
    if let Some(server) = connector() {
        items.push(Listing {
            name: "Hindsight · VM".into(),
            source: "DevSessionArchive  /  stdio".into(),
            detail: if zh {
                "使用已安装的本机连接器，通过现有 SSH 隧道访问项目记忆。"
            } else {
                "Use the installed project memory connector over its existing SSH tunnel."
            }
            .into(),
            options: vec![server],
        })
    }
    for (name, id, source, url, cn, en) in [
        (
            "Hindsight",
            "hindsight",
            "Vectorize",
            "http://127.0.0.1:8888/mcp",
            "连接你自己运行的 Hindsight 服务。可在安装前修改地址。",
            "Connect to your own Hindsight service. Edit its endpoint before installing.",
        ),
        (
            "Microsoft Learn",
            "microsoft-learn",
            "Microsoft",
            "https://learn.microsoft.com/api/mcp",
            "搜索微软技术文档、示例和参考资料。",
            "Search Microsoft documentation and code samples.",
        ),
        (
            "Context7",
            "context7",
            "Upstash",
            "https://mcp.context7.com/mcp",
            "查找开发库的最新文档与用法示例。",
            "Find current library documentation and examples.",
        ),
    ] {
        items.push(Listing {
            name: name.into(),
            source: format!("{source}  /  HTTP"),
            detail: if zh { cn } else { en }.into(),
            options: vec![McpServer {
                name: id.into(),
                enabled: true,
                url: url.into(),
                ..Default::default()
            }],
        });
    }
    Page {
        items,
        cursor: None,
    }
}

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
fn package(v: &Value, base: &McpServer) -> Option<McpServer> {
    if v["transport"]["type"] != "stdio"
        || [
            "runtimeArguments",
            "packageArguments",
            "environmentVariables",
        ]
        .iter()
        .any(|k| !array(&v[k]).is_empty())
        || !v["registryBaseUrl"].is_null()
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
    let (command, args) = match kind {
        "npm"
            if simple(id)
                || id
                    .strip_prefix('@')
                    .and_then(|s| s.split_once('/'))
                    .is_some_and(|(a, b)| simple(a) && simple(b)) =>
        {
            ("npx", vec!["-y".to_owned(), format!("{id}@{version}")])
        }
        "pypi" if simple(id) => ("uvx", vec![format!("{id}=={version}")]),
        _ => return None,
    };
    Some(McpServer {
        command: command.into(),
        args,
        ..base.clone()
    })
}
fn parse(v: Value) -> Load {
    let records = v["servers"].as_array().ok_or("Invalid registry response")?;
    let mut items = Vec::new();
    for row in records.iter().take(12) {
        let meta = &row["_meta"]["io.modelcontextprotocol.registry/official"];
        if meta["status"] != "active" || meta["isLatest"] == false {
            continue;
        }
        let server = &row["server"];
        let Some(id) = label(&server["name"], 180) else {
            continue;
        };
        let Some((_, slug)) = id.rsplit_once('/') else {
            continue;
        };
        if slug.is_empty() {
            continue;
        }
        let name = slug
            .chars()
            .take(64)
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();
        let base = McpServer {
            name,
            enabled: true,
            ..Default::default()
        };
        let mut options = Vec::new();
        for remote in array(&server["remotes"]) {
            if remote["type"] != "streamable-http" {
                continue;
            }
            let Some(url) = label(&remote["url"], 512) else {
                continue;
            };
            if !url.starts_with("https://") || url.contains(['{', '}']) {
                continue;
            }
            let headers = array(&remote["headers"]);
            if !headers.is_empty()
                && (headers.len() != 1
                    || headers[0]["name"] != "Authorization"
                    || headers[0]["isRequired"] == true)
            {
                continue;
            }
            let config = McpServer {
                url: url.into(),
                ..base.clone()
            };
            if arco_core::mcp::validate(std::slice::from_ref(&config)).is_ok() {
                options.push(config);
                break;
            }
        }
        for kind in ["npm", "pypi"] {
            if let Some(s) = array(&server["packages"])
                .iter()
                .filter(|p| p["registryType"] == kind)
                .find_map(|p| package(p, &base))
            {
                options.push(s)
            }
        }
        let version = label(&server["version"], 48).unwrap_or("?");
        items.push(Listing {
            name: label(&server["title"], 100).unwrap_or(slug).into(),
            source: format!("{id}  ·  {version}"),
            detail: label(&server["description"], 700).unwrap_or("").into(),
            options,
        });
    }
    Ok(Page {
        items,
        cursor: label(&v["metadata"]["nextCursor"], 512).map(str::to_owned),
    })
}
pub(super) fn search(query: &str, cursor: Option<&str>) -> Load {
    if query.len() > 128 || query.chars().any(char::is_control) {
        return Err("Invalid query (128 bytes max)");
    }
    let mut url =
        reqwest::Url::parse("https://registry.modelcontextprotocol.io/v0.1/servers").unwrap();
    url.query_pairs_mut()
        .append_pair("search", query)
        .append_pair("version", "latest")
        .append_pair("limit", "12");
    if let Some(c) = cursor {
        url.query_pairs_mut().append_pair("cursor", c);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| "Runtime unavailable")?
        .block_on(async {
            let client = reqwest::Client::builder()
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
                if data.len() + chunk.len() > 1_048_576 {
                    return Err("Registry response exceeds 1 MiB");
                }
                data.extend_from_slice(&chunk);
            }
            parse(serde_json::from_slice(&data).map_err(|_| "Invalid registry JSON")?)
        })
}

#[test]
fn market_never_runs_registry_flags() {
    let base = McpServer::default();
    let mut v = json!({"transport":{"type":"stdio"},"registryType":"npm","identifier":"@org/service","version":"1.2.0"});
    assert_eq!(
        package(&v, &base).unwrap().args,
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
    for id in ["--help", "https://evil.test", "x & cmd", "../local", "a/b"] {
        v["identifier"] = json!(id);
        assert!(package(&v, &base).is_none())
    }
}
#[test]
#[ignore = "queries the public MCP registry without starting any server"]
fn market_live_search() {
    let page = search("context7", None).unwrap();
    assert!(page.items.iter().any(|i| {
        i.source.starts_with("io.github.upstash/context7 ")
            && i.options
                .iter()
                .any(|s| s.url == "https://mcp.context7.com/mcp")
    }));
    println!("registry results: {}", page.items.len());
}
