//! Model services that the user connected with an address and a key, such as a gateway. Pi takes
//! them from an extension, so nothing is written into Pi's own settings.
use super::*;
use arco_proto::{ModelApi, ModelService, ServiceInfo};
use serde_json::json;
use std::{collections::HashMap, fs, io, time::SystemTime};

const SCRIPT: &str = include_str!("services.ts");
const VARIABLE: &str = "ARCO_MODEL_SERVICES";

/// The providers that Pi has by itself. A service with such a name would change that provider.
const BUILT_IN: [&str; 44] = [
    "amazon-bedrock",
    "ant-ling",
    "anthropic",
    "azure",
    "baseten",
    "cerebras",
    "cloudflare-ai-gateway",
    "cloudflare-workers-ai",
    "deepseek",
    "fireworks",
    "github-copilot",
    "google",
    "google-ai-ultra",
    "google-vertex",
    "groq",
    "huggingface",
    "kimi-coding",
    "meta",
    "minimax",
    "minimax-cn",
    "mistral",
    "moonshotai",
    "moonshotai-cn",
    "nvidia",
    "openai",
    "openai-codex",
    "opencode",
    "opencode-go",
    "openrouter",
    "qwen-token-plan",
    "qwen-token-plan-cn",
    "qwen-token-plan-individual",
    "qwen-token-plan-individual-cn",
    "radius",
    "together",
    "typesafe",
    "vercel-ai-gateway",
    "xai",
    "xiaomi",
    "xiaomi-token-plan-ams",
    "xiaomi-token-plan-cn",
    "xiaomi-token-plan-sgp",
    "zai",
    "zai-coding-cn",
];

pub fn is_built_in(provider: &str) -> bool {
    BUILT_IN.contains(&provider)
}

/// Looks up the key of a service when Pi starts.
pub type KeyOf = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The services that Pi is connected to.
pub struct Services {
    connected: Vec<ModelService>,
    /// Where Arco puts the extension and its list.
    folder: PathBuf,
    key: KeyOf,
}

/// The addresses of a service for Anthropic's API, whose clients add `/v1`, and for OpenAI's.
pub fn addresses(base: &str) -> (String, String) {
    let base = base.trim_end_matches('/');
    let version = |part: &str| {
        let mut letters = part.chars();
        letters.next() == Some('v') && letters.next().is_some_and(|c| c.is_ascii_digit())
    };
    match base.rsplit_once('/') {
        Some((root, last)) if version(last) => (root.to_owned(), base.to_owned()),
        _ => (base.to_owned(), format!("{base}/v1")),
    }
}

/// Writes a file unless it is there already. Another Pi may be reading it.
pub(super) fn place(folder: &Path, name: &str, content: &[u8]) -> Result<PathBuf> {
    let path = folder.join(name);
    if fs::read(&path).is_ok_and(|there| there == content) {
        return Ok(path);
    }
    let write = || -> io::Result<()> {
        fs::create_dir_all(folder)?;
        // Concurrent workflow steps can install the same extension in this process.
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let fresh = folder.join(format!(
            "{name}.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        use std::io::Write;
        let mut file = fs::File::create_new(&fresh)?;
        let result = file.write_all(content);
        drop(file);
        result
            .and_then(|_| fs::rename(&fresh, &path))
            .or_else(|error| {
                let _ = fs::remove_file(&fresh);
                if fs::read(&path).is_ok_and(|there| there == content) {
                    Ok(())
                } else {
                    Err(error)
                }
            })
    };
    write().map_err(internal)?;
    Ok(path)
}

impl Services {
    pub fn new(connected: Vec<ModelService>, folder: PathBuf, key: KeyOf) -> Self {
        Self {
            connected,
            folder,
            key,
        }
    }

    /// Has the process load the services when it starts.
    pub(super) fn attach(&self, spec: &mut SpawnSpec) -> Result<()> {
        if self.connected.is_empty() {
            return Ok(());
        }
        let list: Vec<_> = self
            .connected
            .iter()
            .map(|service| {
                let (anthropic, openai) = addresses(&service.base_url);
                let mut entry = json!(service);
                entry["anthropic"] = anthropic.into();
                entry["openai"] = openai.into();
                entry
            })
            .collect();
        let keys: BTreeMap<_, _> = self
            .connected
            .iter()
            .filter_map(|service| Some((&service.id, (self.key)(&service.id)?)))
            .collect();
        let script = place(&self.folder, "model-services.ts", SCRIPT.as_bytes())?;
        let list = json!(list).to_string();
        let list = place(&self.folder, "model-services.json", list.as_bytes())?;
        spec.args.extend(["--extension".into(), script.into()]);
        let passed = json!({"list": list, "keys": keys}).to_string();
        spec.env.insert(VARIABLE.into(), passed.into());
        // A gateway can have a certificate that this computer trusts and Node.js does not know.
        let trust = "NODE_USE_SYSTEM_CA";
        if std::env::var_os(trust).is_none() {
            spec.env.entry(trust.into()).or_insert_with(|| "1".into());
        }
        Ok(())
    }

    /// Where Arco puts what Pi loads.
    pub(super) fn folder(&self) -> &Path {
        &self.folder
    }

    /// What the user calls the connected ones, by ID.
    pub(super) fn names(&self) -> BTreeMap<String, String> {
        let services = self.connected.iter();
        services.map(|s| (s.id.clone(), s.name.clone())).collect()
    }

    pub(super) fn name(&self, id: &str) -> Option<&str> {
        let service = self.connected.iter().find(|service| service.id == id)?;
        Some(&service.name)
    }

    /// The connected ones first, then those that only conversations name, the most used one first.
    pub(super) fn describe(&self, ready: Option<&[String]>, used: &Used) -> Vec<ServiceInfo> {
        let conversations = |id: &str| used.get(id).map_or(0, |(count, _)| *count);
        let is_ready = |id: &str| ready.is_some_and(|ready| ready.iter().any(|name| name == id));
        let connected = self.connected.iter().map(|service| ServiceInfo {
            id: service.id.clone(),
            name: service.name.clone(),
            base_url: Some(service.base_url.clone()),
            api: service.api,
            models: service.models.len() as u32,
            ready: is_ready(&service.id),
            conversations: conversations(&service.id),
        });
        let missing = used.iter().filter(|(id, _)| {
            self.name(id).is_none() && !is_built_in(id) && !is_ready(id) && ready.is_some()
        });
        let mut missing: Vec<_> = missing.collect();
        missing.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
        connected
            .chain(missing.into_iter().map(|(id, (count, api))| ServiceInfo {
                id: id.clone(),
                name: shown_name(id),
                api: *api,
                conversations: *count,
                ..ServiceInfo::default()
            }))
            .collect()
    }
}

/// A name to show for an ID. Kettu puts its own in front of the services it connects.
fn shown_name(id: &str) -> String {
    let id = id.strip_prefix("kettu_").unwrap_or(id);
    let words = id.replace(['_', '-'], " ");
    let mut letters = words.trim().chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// The providers that wrote the newest replies of the stored conversations: how many each, and
/// how it was talked to.
pub(super) type Used = BTreeMap<String, (u32, Option<ModelApi>)>;

type Source = Option<(String, Option<ModelApi>)>;

/// Remembers what it read about a file until the file changes.
#[derive(Default)]
pub(super) struct UsedServices(Mutex<HashMap<PathBuf, (SystemTime, Source)>>);

impl UsedServices {
    pub fn read(&self, sessions: &Path) -> Used {
        let mut known = self.0.lock().unwrap();
        let mut current = HashMap::new();
        let mut used = Used::new();
        for path in session_files(sessions).unwrap_or_default() {
            let Ok(changed) = fs::metadata(&path).and_then(|data| data.modified()) else {
                continue;
            };
            let source = known
                .remove(&path)
                .filter(|(at, _)| *at == changed)
                .map_or_else(|| read_source(&path), |(_, source)| source);
            if let Some((provider, api)) = &source {
                let entry = used.entry(provider.clone()).or_insert((0, *api));
                entry.0 += 1;
            }
            current.insert(path, (changed, source));
        }
        *known = current;
        used
    }
}

fn read_source(path: &Path) -> Source {
    history::last_reply(path, |message| {
        let api = message["api"].clone();
        let provider = string(message, "provider")?.to_owned();
        Some((provider, serde_json::from_value(api).ok()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gateway() -> ModelService {
        ModelService {
            id: "gate".into(),
            name: "Gate".into(),
            base_url: "https://gate.example/".into(),
            models: vec![Default::default()],
            ..ModelService::default()
        }
    }

    #[test]
    fn each_api_gets_the_address_its_client_expects() {
        for (base, anthropic, openai) in [
            ("https://a.test", "https://a.test", "https://a.test/v1"),
            ("https://a.test/v1/", "https://a.test", "https://a.test/v1"),
            (
                "https://a.test/api/v4",
                "https://a.test/api",
                "https://a.test/api/v4",
            ),
            (
                "https://a.test/vault",
                "https://a.test/vault",
                "https://a.test/vault/v1",
            ),
        ] {
            assert_eq!(addresses(base), (anthropic.into(), openai.into()), "{base}");
        }
    }

    #[test]
    fn pi_gets_the_keys_in_a_variable_and_the_rest_in_a_file() {
        let folder = tempfile::tempdir().unwrap();
        let place = folder.path().join("pi");
        let key: KeyOf = Arc::new(|id| (id == "gate").then(|| "secret-key".into()));
        let mut spec = SpawnSpec::new("pi");
        Services::new(Vec::new(), place.clone(), key.clone())
            .attach(&mut spec)
            .unwrap();
        assert!(spec.args.is_empty() && spec.env.is_empty() && !place.exists());
        let services = Services::new(vec![gateway()], place.clone(), key);
        services.attach(&mut spec).unwrap();
        services.attach(&mut SpawnSpec::new("pi")).unwrap();
        assert_eq!(spec.args[0], "--extension");
        let passed = spec.env[std::ffi::OsStr::new(VARIABLE)].to_str().unwrap();
        let passed: Value = serde_json::from_str(passed).unwrap();
        assert_eq!(passed["keys"], json!({"gate": "secret-key"}));
        let list = fs::read_to_string(passed["list"].as_str().unwrap()).unwrap();
        assert!(!list.contains("secret-key"));
        let list: Value = serde_json::from_str(&list).unwrap();
        assert_eq!(list[0]["openai"], "https://gate.example/v1");
        assert_eq!(fs::read_dir(place).unwrap().count(), 2);
    }

    #[test]
    fn a_service_that_only_conversations_name_is_offered() {
        let key: KeyOf = Arc::new(|_| None);
        let services = Services::new(vec![gateway()], PathBuf::new(), key);
        let claude = Some(ModelApi::AnthropicMessages);
        let used = Used::from([
            ("gate".to_owned(), (2, None)),
            ("kettu_magpie".to_owned(), (7, claude)),
            ("openai".to_owned(), (1, None)),
        ]);
        let ready = ["gate".to_owned()];
        let shown = services.describe(Some(&ready), &used);
        assert_eq!(shown.len(), 2, "Pi's own providers are signed in to");
        assert!(shown[0].ready && shown[0].conversations == 2 && shown[0].models == 1);
        let missing = &shown[1];
        assert_eq!(
            (missing.id.as_str(), missing.name.as_str()),
            ("kettu_magpie", "Magpie")
        );
        assert_eq!((missing.conversations, missing.api), (7, claude));
        assert!(missing.base_url.is_none() && !missing.ready);
        // Before Pi has said what it can use, nothing is called missing.
        assert_eq!(services.describe(None, &used).len(), 1);
    }
}
