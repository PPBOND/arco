//! Harnesses are the programs that agents run on. This knows who makes each, how a copy got onto
//! this computer and which command installs or updates it. Commands run only when the user asks.
use crate::{bad_request, internal};
use arco_agent_api::{Result, detection, process::SpawnSpec};
use arco_proto::rpc::HarnessAction;
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

/// Where the newest version is published.
#[derive(Clone, Copy)]
enum Release {
    /// The npm package that installs the program.
    Npm(&'static str),
    Github(&'static str),
    Unknown,
}

pub(crate) struct Maker {
    id: &'static str,
    pub vendor: &'static str,
    pub website: &'static str,
    release: Release,
    /// The maker's installation script for Windows and for other systems.
    scripts: (Option<&'static str>, Option<&'static str>),
    /// Arguments that make a copy from that script update itself without asking anything.
    updater: &'static [&'static str],
}

const fn npm(
    id: &'static str,
    vendor: &'static str,
    website: &'static str,
    package: &'static str,
) -> Maker {
    Maker {
        id,
        vendor,
        website,
        release: Release::Npm(package),
        scripts: (None, None),
        updater: &[],
    }
}

const MAKERS: &[Maker] = &[
    #[cfg(all(windows, target_arch = "x86_64"))]
    Maker {
        id: "magpie",
        vendor: "PPBOND",
        website: "https://github.com/PPBOND/magpie-harness",
        release: Release::Github("PPBOND/magpie-harness"),
        scripts: (None, None),
        updater: &[],
    },
    Maker {
        id: "claude",
        vendor: "Anthropic",
        website: "https://code.claude.com/docs",
        release: Release::Npm("@anthropic-ai/claude-code"),
        scripts: (
            Some("https://claude.ai/install.ps1"),
            Some("https://claude.ai/install.sh"),
        ),
        updater: &["update"],
    },
    npm(
        "codex",
        "OpenAI",
        "https://developers.openai.com/codex/cli",
        "@openai/codex",
    ),
    npm(
        "pi",
        "Earendil Works",
        "https://pi.dev",
        "@earendil-works/pi-coding-agent",
    ),
    Maker {
        id: "antigravity",
        vendor: "Google",
        website: "https://antigravity.google",
        release: Release::Unknown,
        scripts: (
            Some("https://antigravity.google/cli/install.ps1"),
            Some("https://antigravity.google/cli/install.sh"),
        ),
        updater: &["update"],
    },
    Maker {
        id: "goose",
        vendor: "Agentic AI Foundation",
        website: "https://goose-docs.ai",
        release: Release::Github("aaif-goose/goose"),
        scripts: (
            None,
            Some("https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh"),
        ),
        updater: &["update"],
    },
    Maker {
        id: "devin",
        vendor: "Cognition",
        website: "https://docs.devin.ai",
        release: Release::Unknown,
        scripts: (
            Some("https://static.devin.ai/cli/setup.ps1"),
            Some("https://cli.devin.ai/install.sh"),
        ),
        updater: &[],
    },
    Maker {
        id: "kiro",
        vendor: "Amazon",
        website: "https://kiro.dev/cli",
        release: Release::Unknown,
        scripts: (
            Some("https://cli.kiro.dev/install.ps1"),
            Some("https://cli.kiro.dev/install"),
        ),
        updater: &[],
    },
    Maker {
        id: "cursor",
        vendor: "Cursor",
        website: "https://cursor.com/cli",
        release: Release::Unknown,
        scripts: (
            Some("https://cursor.com/install?win32=true"),
            Some("https://cursor.com/install"),
        ),
        updater: &[],
    },
    npm(
        "gemini",
        "Google",
        "https://geminicli.com",
        "@google/gemini-cli",
    ),
    npm("opencode", "Anomaly", "https://opencode.ai", "opencode-ai"),
    npm(
        "copilot",
        "GitHub",
        "https://github.com/features/copilot/cli",
        "@github/copilot",
    ),
    npm("cline", "Cline", "https://cline.bot", "cline"),
    npm(
        "kimi",
        "Moonshot AI",
        "https://www.kimi.com/code",
        "@moonshot-ai/kimi-code",
    ),
    npm(
        "qwen-code",
        "Qwen",
        "https://github.com/QwenLM/qwen-code",
        "@qwen-code/qwen-code",
    ),
    npm("droid", "Factory", "https://factory.ai", "droid"),
    npm("amp", "Amp", "https://ampcode.com", "amp-acp"),
    npm(
        "auggie",
        "Augment Code",
        "https://www.augmentcode.com",
        "@augmentcode/auggie",
    ),
    npm("kilo", "Kilo", "https://kilo.ai", "@kilocode/cli"),
    npm("grok", "xAI", "https://x.ai", "@xai-official/grok"),
    npm(
        "deepseek",
        "DeepSeek",
        "https://github.com/deepseek-ai/deepseek-harness",
        "@deepseek-ai/dsh",
    ),
    npm(
        "codebuddy",
        "Tencent",
        "https://www.codebuddy.ai/cli",
        "@tencent-ai/codebuddy-code",
    ),
    Maker {
        id: "vibe",
        vendor: "Mistral AI",
        website: "https://docs.mistral.ai/mistral-vibe/introduction",
        release: Release::Unknown,
        scripts: (None, None),
        updater: &[],
    },
];

pub(crate) fn maker(harness: &str) -> Option<&'static Maker> {
    MAKERS.iter().find(|maker| maker.id == harness)
}

/// How a copy was installed, as far as its place tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Npm {
        /// npm's folder for global packages, two levels above them on Unix.
        prefix: PathBuf,
        /// From the same manifest that identified this installation.
        version: Option<String>,
    },
    Winget {
        id: String,
    },
    Brew {
        name: String,
        cask: bool,
    },
    /// Another package manager, whose commands Arco does not know.
    Other,
    /// The maker's own script, or a copy the user put there.
    Native,
}

impl Source {
    pub fn name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Npm { .. } => "npm",
            Self::Winget { .. } => "winget",
            Self::Brew { .. } => "brew",
            Self::Native => "native",
            Self::Other => return None,
        })
    }
}

fn part(path: &Path) -> Option<&str> {
    path.file_name()?.to_str()
}

pub(crate) fn source(maker: Option<&Maker>, program: &Path) -> Source {
    let real = program
        .canonicalize()
        .map(crate::files::display_path)
        .unwrap_or_else(|_| program.to_owned());
    if real.components().any(|part| {
        [".pnpm", ".bun", ".yarn", ".volta", "pnpm"]
            .iter()
            .any(|manager| part.as_os_str().eq_ignore_ascii_case(manager))
    }) {
        return Source::Other;
    }
    if let Some(Release::Npm(package)) = maker.map(|maker| maker.release)
        && let Some(source) = npm_source(&real, package)
    {
        return source;
    }
    // How Node.js itself was installed says nothing about the packages in it. On Windows npm puts
    // their commands beside Node.js.
    let in_node = real.ancestors().any(|f| part(f) == Some("node_modules"))
        || real
            .parent()
            .is_some_and(|folder| folder.join("node_modules").is_dir());
    if in_node {
        return Source::Other;
    }
    for folder in real.ancestors().skip(1) {
        let Some(name) = part(folder) else { continue };
        let parent = folder.parent().and_then(part).unwrap_or_default();
        if parent.eq_ignore_ascii_case("Packages")
            && let Some((id, _)) = name.split_once("_Microsoft.Winget.Source")
        {
            return Source::Winget { id: id.into() };
        }
        if matches!(parent, "Cellar" | "Caskroom") {
            return Source::Brew {
                name: name.into(),
                cask: parent == "Caskroom",
            };
        }
    }
    Source::Native
}

fn package_file(modules: &Path, package: &str) -> Option<serde_json::Value> {
    let data = std::fs::read(modules.join(package).join("package.json")).ok()?;
    serde_json::from_slice(&data).ok()
}

/// A global npm installation has the program inside the package or beside `node_modules`.
fn npm_source(program: &Path, package: &str) -> Option<Source> {
    let installed = |prefix: &Path, mut doc: serde_json::Value| Source::Npm {
        prefix: prefix.to_owned(),
        version: match doc.get_mut("version") {
            Some(serde_json::Value::String(version)) => Some(std::mem::take(version)),
            _ => None,
        },
    };
    let folder = program.parent()?;
    if cfg!(windows)
        && let Some(doc) = package_file(&folder.join("node_modules"), package)
    {
        return Some(installed(folder, doc));
    }
    let is_modules = |folder: &&Path| part(folder) == Some("node_modules");
    // The outermost one, because the program can be in a package that this one brings along, as
    // Codex's is. A package that another one or a project brought along is not the user's to
    // update. Only for a global one npm puts the commands into the prefix.
    let modules = program.ancestors().filter(is_modules).last()?;
    if !program.starts_with(modules.join(package)) {
        return None;
    }
    let holder = modules.parent()?;
    let (prefix, commands, extension) = if cfg!(windows) {
        (holder, holder.to_owned(), ".cmd")
    } else {
        let prefix = holder.parent().filter(|_| part(holder) == Some("lib"))?;
        (prefix, prefix.join("bin"), "")
    };
    let doc = package_file(modules, package)?;
    let has_command = |name: &str| commands.join(format!("{name}{extension}")).exists();
    let found = match &doc["bin"] {
        serde_json::Value::Object(names) => names.keys().any(|name| has_command(name)),
        _ => has_command(package.rsplit('/').next()?),
    };
    found.then(|| installed(prefix, doc))
}

/// The version in the package that npm installed, without starting the program.
pub(crate) fn npm_version(maker: Option<&Maker>, source: &Source) -> Option<String> {
    match (maker?.release, source) {
        (Release::Npm(_), Source::Npm { version, .. }) => version.clone(),
        _ => None,
    }
}

/// A command, as the user reads it and as it runs.
#[derive(Clone, Debug)]
pub(crate) struct Command {
    pub shown: String,
    pub spec: SpawnSpec,
    /// It may ask something, so it runs in a terminal window.
    pub asks: bool,
}

fn on_path(command: &str) -> Option<PathBuf> {
    let names: Vec<String> = if cfg!(windows) {
        ["exe", "cmd"].map(|ext| format!("{command}.{ext}")).into()
    } else {
        vec![command.into()]
    };
    detection::path_index().find(&names)
}

/// npm without its batch file, which would rewrite arguments.
fn npm_program(near: Option<&Path>) -> Option<SpawnSpec> {
    let name = if cfg!(windows) { "npm.cmd" } else { "npm" };
    let program = near
        .map(|folder| folder.join(name))
        .filter(|path| path.is_file())
        .or_else(|| on_path("npm"))?;
    if cfg!(windows) {
        let folder = program.parent()?;
        let script = folder.join("node_modules/npm/bin/npm-cli.js");
        let node = [folder.join("node.exe")].into_iter().find(|p| p.is_file());
        if let (true, Some(node)) = (script.is_file(), node.or_else(|| on_path("node"))) {
            let mut spec = SpawnSpec::new(node);
            spec.args.push(script.into());
            return Some(spec);
        }
    }
    Some(SpawnSpec::new(program))
}

fn plain(program: &str, args: &[&str]) -> Option<Command> {
    let mut spec = SpawnSpec::new(on_path(program)?);
    spec.args.extend(args.iter().map(Into::into));
    Some(Command {
        shown: format!("{program} {}", args.join(" ")),
        spec,
        asks: false,
    })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) fn managed_magpie(program: &Path) -> bool {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .is_some_and(|p| {
            crate::files::display_path(program.to_owned())
                == p.join("Programs/ArcoMagpie/arco-magpie.exe")
        })
}

#[cfg(all(windows, target_arch = "x86_64"))]
pub(crate) fn magpie_version(program: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    if !managed_magpie(program) {
        return None;
    }
    let meta = std::fs::metadata(program).ok()?;
    if meta.len() > 128 * 1024 * 1024 {
        return None;
    }
    let stamp = (meta.modified().ok()?, meta.len());
    type Cached = ((std::time::SystemTime, u64), Option<String>);
    static CACHE: std::sync::Mutex<Option<Cached>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap();
    if let Some((seen, v)) = cache.as_ref()
        && *seen == stamp
    {
        return v.clone();
    }
    let mut digest = Sha256::new();
    let mut file = std::fs::File::open(program).ok()?;
    let mut buf = [0u8; 65536];
    loop {
        let n = std::io::Read::read(&mut file, &mut buf).ok()?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    let hash = faster_hex::hex_string(&digest.finalize());
    let version = match hash.as_str() {
        "abe0c72bc8a3248542215de061c65223a4e7598c2206aa6d8cd5fd4563154b16" => {
            Some("0.1.1".to_owned())
        }
        "6976bacbeac08e59b1c6d8b887bcc0c2ab380cf9ca769097f9c6d4dceb8c8920" => {
            Some("0.2.0".to_owned())
        }
        "199404d710c8942e8d288abff6b2bcfd6a94766b57529deaf5a2bdd6595e1d8b" => {
            Some("0.3.0".to_owned())
        }
        "748fc8d4a521a834830e7dd954cd3dac58451e5b5a26195b550cad0a2a2fc151" => {
            Some("0.4.0".to_owned())
        }
        "d94537c2e705608f466ec8b1911c90bad6527a3daeba5b3d4e8fe79360ff778e" => {
            Some("0.5.0".to_owned())
        }
        "1f9a15dfd5047a270aa0882d4cf96f24fe89effc28b8159e2daf9a71efb30447" => {
            Some("0.5.1".to_owned())
        }
        _ => {
            let data = std::fs::read(program.with_file_name("release.json")).ok()?;
            let record: serde_json::Value = serde_json::from_slice(&data).ok()?;
            let v = record["version"].as_str()?;
            (record["digest"] == hash && parts(v).is_some()).then(|| v.to_owned())
        }
    };
    *cache = Some((stamp, version.clone()));
    version
}

/// How to install a harness that is not here. `None` leaves it to the maker's website.
pub(crate) fn install(maker: &Maker) -> Option<Command> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if maker.id == "magpie" {
        let mut spec = SpawnSpec::new(on_path("pwsh")?);
        spec.env
            .insert("ARCO_MAGPIE_ACTION".into(), "install".into());
        spec.args.extend(
            [
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                include_str!("harness/magpie.ps1"),
            ]
            .map(Into::into),
        );
        return Some(Command {
            shown: "GitHub · PPBOND/magpie-harness · Windows x64".into(),
            spec,
            asks: false,
        });
    }
    let script = if cfg!(windows) {
        maker.scripts.0
    } else {
        maker.scripts.1
    };
    if let Some(url) = script {
        let (shown, mut spec) = if cfg!(windows) {
            let line = format!("irm {url} | iex");
            let mut spec = SpawnSpec::new(on_path("powershell")?);
            spec.args
                .extend(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command"].map(Into::into));
            (line, spec)
        } else {
            let mut spec = SpawnSpec::new("/bin/sh");
            spec.args.push("-c".into());
            (format!("curl -fsSL {url} | bash"), spec)
        };
        spec.args.push(shown.clone().into());
        return Some(Command {
            shown,
            spec,
            asks: true,
        });
    }
    let Release::Npm(package) = maker.release else {
        return None;
    };
    let mut spec = npm_program(None)?;
    spec.args
        .extend(["install", "-g", package].map(std::ffi::OsString::from));
    Some(Command {
        shown: format!("npm install -g {package}"),
        spec,
        asks: true,
    })
}

/// How to update this copy the way it was installed. `None` when Arco does not know.
pub(crate) fn update(maker: &Maker, source: &Source, program: &Path) -> Option<Command> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if maker.id == "magpie" {
        magpie_version(program)?;
        let mut cmd = install(maker)?;
        cmd.spec
            .env
            .insert("ARCO_MAGPIE_ACTION".into(), "update".into());
        return Some(cmd);
    }
    match source {
        Source::Npm { prefix, .. } => {
            let Release::Npm(package) = maker.release else {
                return None;
            };
            let bin = if cfg!(windows) {
                prefix.clone()
            } else {
                prefix.join("bin")
            };
            let mut spec = npm_program(Some(&bin))?;
            let wanted = format!("{package}@latest");
            spec.args
                .extend(["install", "-g", &wanted, "--no-fund", "--no-audit"].map(Into::into));
            spec.args.push("--prefix".into());
            spec.args.push(prefix.into());
            Some(Command {
                shown: format!("npm install -g {wanted}"),
                spec,
                asks: false,
            })
        }
        Source::Winget { id } => plain(
            "winget",
            &[
                "upgrade",
                "--id",
                id,
                "--exact",
                "--silent",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ],
        ),
        Source::Brew { name, cask } => {
            if *cask {
                plain("brew", &["upgrade", "--cask", name])
            } else {
                plain("brew", &["upgrade", name])
            }
        }
        Source::Native if !maker.updater.is_empty() => {
            let mut spec = SpawnSpec::new(program);
            spec.args.extend(maker.updater.iter().map(Into::into));
            let name = program.file_stem()?.to_string_lossy();
            Some(Command {
                shown: format!("{name} {}", maker.updater.join(" ")),
                spec,
                asks: false,
            })
        }
        Source::Native | Source::Other => None,
    }
}

pub(crate) fn uninstall(maker: &Maker, source: &Source, program: &Path) -> Option<Command> {
    #[cfg(all(windows, target_arch = "x86_64"))]
    if maker.id == "magpie" {
        magpie_version(program)?;
        let mut cmd = install(maker)?;
        cmd.spec
            .env
            .insert("ARCO_MAGPIE_ACTION".into(), "uninstall".into());
        cmd.shown = format!("Uninstall {}", program.display());
        return Some(cmd);
    }
    let _ = program;
    match source {
        Source::Npm { prefix, .. } => {
            let Release::Npm(package) = maker.release else {
                return None;
            };
            let bin = if cfg!(windows) {
                prefix.clone()
            } else {
                prefix.join("bin")
            };
            let mut spec = npm_program(Some(&bin))?;
            spec.args.extend(
                ["uninstall", "-g", package, "--ignore-scripts", "--prefix"].map(Into::into),
            );
            spec.args.push(prefix.into());
            Some(Command {
                shown: format!(
                    "npm uninstall -g {package} --ignore-scripts --prefix {}",
                    prefix.display()
                ),
                spec,
                asks: false,
            })
        }
        Source::Winget { id } if !id.starts_with('-') => {
            plain("winget", &["uninstall", "--id", id, "--exact", "--silent"])
        }
        Source::Brew { name, cask } if !name.starts_with('-') => {
            if *cask {
                plain("brew", &["uninstall", "--cask", name])
            } else {
                plain("brew", &["uninstall", name])
            }
        }
        _ => None,
    }
}

pub(crate) fn command(
    maker: Option<&Maker>,
    program: Option<(&Source, &Path)>,
    action: HarnessAction,
) -> Option<Command> {
    match (action, program) {
        (HarnessAction::Install, _) => install(maker?),
        (HarnessAction::Update, Some((source, program))) => update(maker?, source, program),
        (HarnessAction::Uninstall, Some((source, program))) => uninstall(maker?, source, program),
        _ => None,
    }
}

/// Asks the public registry for a maker's newest version. Only the package's name is sent.
pub(crate) async fn latest(maker: &Maker) -> Result<Option<String>> {
    let (url, field) = match maker.release {
        Release::Npm(package) => {
            let package = package.replacen('/', "%2f", 1);
            (
                format!("https://registry.npmjs.org/{package}/latest"),
                "version",
            )
        }
        Release::Github(repository) => (
            format!("https://api.github.com/repos/{repository}/releases/latest"),
            "tag_name",
        ),
        Release::Unknown => return Ok(None),
    };
    let http = reqwest::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(20))
        .user_agent("Arco")
        .build()
        .map_err(internal)?;
    let mut response = http
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| internal(error.without_url()))?;
    let mut data = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| internal(error.without_url()))?
    {
        if data.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(internal("The answer about the newest version is too long"));
        }
        data.extend_from_slice(&chunk);
    }
    let doc: serde_json::Value = serde_json::from_slice(&data).map_err(internal)?;
    let version = doc[field].as_str().map(|v| v.trim_start_matches('v'));
    let version = version.filter(|version| parts(version).is_some());
    version
        .map(|version| Some(version.to_owned()))
        .ok_or_else(|| bad_request("The answer about the newest version makes no sense"))
}

/// The numbers of a version, and whether it is a finished one.
fn parts(version: &str) -> Option<(Vec<u64>, bool)> {
    let version = version.split('+').next()?;
    let (numbers, finished) = match version.split_once('-') {
        Some((numbers, _)) => (numbers, false),
        None => (version, true),
    };
    let numbers = numbers.split('.').map(|number| number.parse().ok());
    Some((numbers.collect::<Option<_>>()?, finished))
}

/// The version number in what a program says about itself, such as `goose 1.64.0`.
pub(crate) fn number(version: &str) -> &str {
    version
        .split_whitespace()
        .map(|word| word.trim_start_matches('v').trim_matches(['(', ')', ',']))
        .find(|word| word.contains('.') && parts(word).is_some())
        .unwrap_or(version)
}

pub(crate) fn newer(latest: &str, current: &str) -> bool {
    match (parts(latest), parts(number(current))) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

#[cfg(test)]
#[path = "harness/tests.rs"]
mod tests;
