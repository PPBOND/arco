//! Pi keeps a sign-in for each provider and asks for it in a terminal, so each gets a window of
//! its own. What the user types there, such as an API key, never passes through Arco.
use super::*;
use arco_agent_api::{SignInPrompt, terminal};
use arco_proto::AuthMethod;

/// Provider, name, and whether Pi signs in with an account there instead of an API key.
const PROVIDERS: [(&str, &str, bool); 13] = [
    ("openai-codex", "ChatGPT (Codex)", true),
    ("openai", "ChatGPT", true),
    ("github-copilot", "GitHub Copilot", true),
    ("google-ai-ultra", "Google AI Ultra", true),
    ("kimi-coding", "Kimi Code", true),
    ("xai", "SuperGrok / X Premium", true),
    ("meta", "Meta Muse", true),
    ("anthropic", "Anthropic", false),
    ("google", "Google Gemini", false),
    ("openrouter", "OpenRouter", false),
    ("deepseek", "DeepSeek", false),
    ("zai", "Z.AI Coding Plan", false),
    ("zai-coding-cn", "Z.AI Coding Plan (China)", false),
];

/// The providers Pi had credentials for when it last ran. `None` until then.
pub(super) type Ready = Arc<Mutex<Option<Vec<String>>>>;

pub(super) fn name(provider: &str) -> &str {
    let known = PROVIDERS.iter().find(|(id, ..)| *id == provider);
    known.map_or(provider, |(_, name, _)| name)
}

fn known(provider: &str) -> Result<()> {
    if PROVIDERS.iter().any(|(id, ..)| *id == provider) {
        Ok(())
    } else {
        Err(bad_request("Pi's sign-in to this provider is not known"))
    }
}

pub(super) fn state_of(ready: Option<&[String]>) -> AuthState {
    match ready {
        None => AuthState::Unknown,
        Some([]) => AuthState::Required,
        Some(_) => AuthState::Ok,
    }
}

pub(super) fn describe(
    ready: Option<&[String]>,
    services: &Services,
    used: &services::Used,
) -> AgentAuth {
    let shown = |id: &'_ String| services.name(id).unwrap_or(name(id)).to_owned();
    let names: Vec<_> = ready.into_iter().flatten().map(shown).collect();
    AgentAuth {
        services: services.describe(ready, used),
        state: state_of(ready),
        methods: PROVIDERS
            .into_iter()
            .map(|(id, name, account)| AuthMethod {
                id: id.into(),
                name: name.into(),
                description: (!account).then(|| "API key".into()),
                signed_in: Some(ready.is_some_and(|ready| ready.iter().any(|ready| ready == id))),
                terminal: true,
            })
            .collect(),
        account: (!names.is_empty()).then(|| names.join(" · ")),
        ..AgentAuth::default()
    }
}

impl PiAgent {
    fn auth_command(&self, action: &str, provider: &str) -> Result<SpawnSpec> {
        known(provider)?;
        let mut spec = self.own_command()?;
        spec.args
            .extend(["auth", action, provider].map(std::ffi::OsString::from));
        Ok(spec)
    }

    pub(super) fn sign_in(&self, provider: &str) -> Result<SignIn> {
        let spec = self.auth_command("login", provider)?;
        let title = format!("Pi - {}", name(provider));
        let ready = self.ready.clone();
        let prompt = SignInPrompt {
            message: Some("Finish signing in in the terminal window".into()),
            terminal: true,
            ..SignInPrompt::default()
        };
        Ok(SignIn::waiting(prompt, async move {
            let done = terminal::run(spec, &title).await.map_err(internal)?;
            // The next look at Pi reads again what it has credentials for.
            *ready.lock().unwrap() = None;
            if done {
                Ok(())
            } else {
                Err(AgentError::new(
                    ErrorCode::AuthRequired,
                    "Pi closed without a sign-in",
                ))
            }
        }))
    }

    pub(super) async fn log_out(&self, provider: &str) -> Result<Option<String>> {
        let spec = self.auth_command("logout", provider)?;
        let output = process::run(spec, Duration::from_secs(30)).await;
        let output = output.map_err(internal)?;
        if !output.status.success() {
            let last = output.stderr.lines().rfind(|line| !line.trim().is_empty());
            return Err(internal(last.unwrap_or("Pi did not sign out")));
        }
        *self.ready.lock().unwrap() = None;
        // Credentials can also come from the environment or `models.json`, which stay.
        let said = output.stdout.trim();
        Ok(said
            .starts_with("No stored credentials")
            .then(|| said.to_owned()))
    }

    /// Starts Pi once to learn which providers it has credentials for.
    pub(super) async fn look_for_credentials(&self) {
        if self.ready.lock().unwrap().is_some() {
            return;
        }
        let (sink, _events) = mpsc::unbounded_channel();
        let home = std::env::home_dir();
        let started = self.launch(home, Launch::New, &BTreeMap::new(), sink).await;
        if let Ok(session) = started {
            session.detach().await;
        }
    }
}

#[test]
fn each_provider_says_whether_it_is_signed_in() {
    let services = Services::new(Vec::new(), PathBuf::new(), Arc::new(|_| None));
    let describe = |ready| describe(ready, &services, &Default::default());
    let ready = ["github-copilot".to_owned(), "mock".to_owned()];
    let auth = describe(Some(&ready));
    assert_eq!(auth.state, AuthState::Ok);
    assert_eq!(auth.account.as_deref(), Some("GitHub Copilot · mock"));
    let signed_in: Vec<_> = auth
        .methods
        .iter()
        .filter(|method| method.signed_in == Some(true))
        .map(|method| method.id.as_str())
        .collect();
    assert_eq!(signed_in, ["github-copilot"]);
    assert_eq!(describe(Some(&[])).state, AuthState::Required);
    assert_eq!(describe(None).state, AuthState::Unknown);
}
