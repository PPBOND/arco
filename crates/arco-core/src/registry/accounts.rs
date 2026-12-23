//! Agents that the user added: a harness with another folder, and so with another sign-in and
//! other conversations. Nothing here starts a program.
use arco_proto::{
    harness_of, is_added_agent,
    rpc::{AccountFolder, AgentSettings, Settings},
};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

/// How a harness finds the folder with its sign-in, settings and conversations.
pub(crate) struct Harness {
    pub id: &'static str,
    pub name: &'static str,
    /// The environment variable that names the folder.
    pub variable: &'static str,
    /// Where it is in the user's folder without that variable.
    usual: &'static str,
    /// The program looks for a folder of this name inside the one that stands for the account,
    /// and takes it as an argument instead of from the variable.
    inner: Option<&'static str>,
    /// The first version that keeps accounts apart.
    pub since: Option<[u32; 3]>,
    /// Files and folders that only a folder of this harness has.
    marks: &'static [&'static str],
    /// How another desktop app names the folders it creates for this harness.
    elsewhere: &'static str,
}

pub(crate) const HARNESSES: &[Harness] = &[
    #[cfg(feature = "claude")]
    Harness {
        id: "claude",
        name: "Claude Code",
        variable: "CLAUDE_CONFIG_DIR",
        usual: ".claude",
        inner: None,
        since: None,
        marks: &[".claude.json", ".credentials.json", "projects"],
        elsewhere: "claude-code~",
    },
    #[cfg(feature = "codex")]
    Harness {
        id: "codex",
        name: "Codex",
        variable: "CODEX_HOME",
        usual: ".codex",
        inner: None,
        since: None,
        marks: &["config.toml", "sessions", "state_5.sqlite", "auth.json"],
        elsewhere: "codex~",
    },
    #[cfg(feature = "antigravity-store")]
    Harness {
        id: "antigravity",
        name: "Antigravity",
        variable: "ANTIGRAVITY_GEMINI_DIR",
        usual: ".gemini",
        inner: Some(".gemini"),
        since: Some([1, 5, 16]),
        marks: &["antigravity-cli"],
        elsewhere: "antigravity~",
    },
];

/// The harness of an agent, when it can run several.
pub(crate) fn harness(agent: &str) -> Option<&'static Harness> {
    let id = harness_of(agent);
    HARNESSES.iter().find(|harness| harness.id == id)
}

fn canonical(folder: &Path) -> Option<PathBuf> {
    if !folder.is_absolute() {
        return None;
    }
    let path = folder.canonicalize().ok()?;
    path.to_str()?;
    path.is_dir().then(|| crate::files::display_path(path))
}

/// Whether two paths lead to one folder.
fn same(one: &Path, other: &Path) -> bool {
    canonical(one).is_some_and(|one| canonical(other).is_some_and(|other| key(&one) == key(&other)))
}

fn key(folder: &Path) -> String {
    let path = folder.to_string_lossy();
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.into_owned()
    }
}

impl Harness {
    /// The ID of the agent with this folder. It stays the same across restarts, other spellings
    /// of the path and changes to the agent's name.
    pub fn agent_id(&self, folder: &Path) -> Option<String> {
        let digest = crate::sha256_hex(key(&canonical(folder)?).as_bytes());
        Some(format!("{}-{}", self.id, &digest[..16]))
    }

    /// What an agent is called until the user names it. Only the folder's last part is shown.
    pub fn agent_name(&self, folder: &Path) -> String {
        let named = folder.parent().filter(|_| self.inner.is_some());
        let folder = named.unwrap_or(folder).file_name();
        let folder = folder.and_then(|name| name.to_str()).unwrap_or("");
        let name: String = folder
            .strip_prefix(self.elsewhere)
            .unwrap_or(folder)
            .chars()
            .filter(|ch| !ch.is_control())
            .take(40)
            .collect();
        match name.trim() {
            "" => self.name.into(),
            name => format!("{} · {name}", self.name),
        }
    }

    /// The folder that the program uses when this one stands for the account.
    pub fn account_folder(&self, folder: PathBuf) -> PathBuf {
        match self.inner {
            Some(inner) if folder.file_name() != Some(inner.as_ref()) => folder.join(inner),
            _ => folder,
        }
    }

    /// The folder in an agent's launch settings, however the variable is spelled.
    fn configured<'a>(&self, config: &'a AgentSettings) -> impl Iterator<Item = &'a String> {
        let variable = self.variable;
        config
            .env
            .iter()
            .filter(move |(key, _)| key.eq_ignore_ascii_case(variable))
            .map(|(_, folder)| folder)
    }

    /// The folder of an added agent. One that is missing, ambiguous or leads somewhere else has
    /// none, so the agent never falls back to the harness's own sign-in.
    fn added_folder(&self, id: &str, config: &AgentSettings) -> Option<PathBuf> {
        let mut folders = self.configured(config);
        let folder = canonical(Path::new(folders.next()?))?;
        (folders.next().is_none() && self.agent_id(&folder).as_deref() == Some(id))
            .then_some(folder)
    }

    /// Whether the user added this folder as an agent, enabled or not.
    fn claims(&self, settings: &Settings, folder: &Path) -> bool {
        self.agent_id(folder).is_some_and(|id| {
            settings
                .agents
                .get(&id)
                .is_some_and(|config| self.added_folder(&id, config).is_some())
        })
    }

    /// The folder of the harness's own agent: Arco's setting, then an inherited variable, then
    /// the usual place. An agent session passes its variable to the programs it starts. When Arco
    /// is started from one, the variable must not displace an agent the user added. That agent
    /// would vanish and its listed conversations would fail to open.
    pub fn own_folder(&self, settings: &Settings, home: &Path) -> PathBuf {
        let inherited = std::env::var_os(self.variable).filter(|_| self.inner.is_none());
        self.choose_folder(
            settings,
            inherited.map(PathBuf::from),
            home.join(self.usual),
        )
    }

    fn choose_folder(
        &self,
        settings: &Settings,
        inherited: Option<PathBuf>,
        usual: PathBuf,
    ) -> PathBuf {
        let own = settings.agents.get(self.id);
        if let Some(folder) = own.and_then(|config| config.env.get(self.variable)) {
            return folder.into();
        }
        let Some(inherited) = inherited else {
            return usual;
        };
        // When the usual folder is an added agent too, one is displaced anyway. Keep the
        // inherited one.
        if self.claims(settings, &inherited) && !self.claims(settings, &usual) {
            return usual;
        }
        inherited
    }

    /// Every added agent that can run, beside the harness's own one with these folders.
    pub fn added(&self, settings: &Settings, own: &[PathBuf]) -> BTreeMap<String, PathBuf> {
        settings
            .agents
            .iter()
            .filter(|(id, _)| is_added_agent(id) && harness_of(id) == self.id)
            .filter_map(|(id, config)| Some((id.clone(), self.added_folder(id, config)?)))
            .filter(|(_, folder)| !own.iter().any(|own| same(own, folder)))
            .collect()
    }

    /// Whether this folder looks like one of the harness.
    fn uses(&self, folder: &Path) -> bool {
        self.marks.iter().any(|mark| folder.join(mark).exists())
    }

    /// The agent that this folder would become. `None` when an agent has it already.
    pub fn vacant(&self, settings: &Settings, own: &[PathBuf], folder: &Path) -> Option<String> {
        let id = self.agent_id(folder)?;
        let taken = settings.agents.contains_key(&id) || own.iter().any(|own| same(own, folder));
        (!taken).then_some(id)
    }
}

/// Folders of a harness that no agent uses: the usual one, those of another desktop app and the
/// ones Arco created for agents that were removed.
pub(crate) fn folders(
    settings: &Settings,
    home: &Path,
    created: &Path,
    own: impl Fn(&Harness) -> Vec<PathBuf>,
) -> Vec<AccountFolder> {
    let mut found = Vec::new();
    for harness in HARNESSES {
        let own = own(harness);
        let mut paths = vec![home.join(harness.usual)];
        let ours = format!("{}-", harness.id);
        for (parent, prefix) in [
            (home.join(".kettu/agents"), harness.elsewhere),
            (created.to_owned(), ours.as_str()),
        ] {
            for entry in std::fs::read_dir(parent).into_iter().flatten().flatten() {
                let name = entry.file_name();
                let named = name.to_str().and_then(|name| name.strip_prefix(prefix));
                if named.is_some_and(|rest| !rest.is_empty())
                    && entry.file_type().is_ok_and(|kind| kind.is_dir())
                {
                    paths.push(entry.path());
                }
            }
        }
        paths.sort();
        let mut seen = HashSet::new();
        for path in paths {
            let path = harness.account_folder(path);
            if let Some(id) = harness.vacant(settings, &own, &path)
                && harness.uses(&path)
                && seen.insert(id)
            {
                found.push(AccountFolder {
                    harness: harness.id.into(),
                    name: harness.agent_name(&path),
                    folder: path.to_string_lossy().into_owned(),
                });
            }
        }
    }
    found
}

/// The account folder in one that the user picked or Arco created for a new agent. It holds the
/// harness's files or nothing yet.
pub(crate) fn prepare(harness: &Harness, picked: &Path) -> Option<PathBuf> {
    let empty =
        |folder: &Path| std::fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_none());
    let folder = harness.account_folder(picked.to_owned());
    if folder != picked && empty(picked) {
        std::fs::create_dir(&folder).ok()?;
    }
    (harness.uses(&folder) || empty(&folder)).then_some(folder)
}

#[cfg(all(test, feature = "claude", feature = "codex"))]
#[path = "accounts/tests.rs"]
mod tests;
