//! Signing in over ACP: the agent's own `authenticate`, or its program in a terminal window
//! (`terminal` methods), with `logout` and `auth/status` where the agent has them.
use super::*;
use arco_agent_api::{SignIn, SignInPrompt, process::decides_code, terminal};

/// What a `terminal` method adds to the command that Arco starts the agent with.
#[derive(Clone, Debug, Default)]
pub(crate) struct TerminalLogin {
    args: Vec<String>,
    env: BTreeMap<String, String>,
    /// `args` are a command of their own instead of more for the usual one.
    alone: bool,
}

pub(crate) type TerminalLogins = HashMap<String, TerminalLogin>;

impl TerminalLogin {
    fn read(method: &Value) -> Option<Self> {
        let args = array(&method["args"]).map(|arg| Some(arg.as_str()?.to_owned()));
        let env = method["env"].as_object().into_iter().flatten();
        let env = env.map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())));
        let login = Self {
            args: args.collect::<Option<_>>()?,
            env: env.collect::<Option<_>>()?,
            alone: false,
        };
        (!login.env.keys().any(|key| decides_code(key))).then_some(login)
    }
}

pub(crate) fn methods(initial: &Value, dialect: Dialect) -> (Vec<AuthMethod>, TerminalLogins) {
    let mut logins = TerminalLogins::new();
    let methods = array(&initial["authMethods"]).filter_map(|method| {
        let id = string(method, "id")?;
        let own = dialect.sign_in_command(&id);
        let terminal = method["type"] == "terminal" || own.is_some();
        let mut description = string(method, "description");
        if let Some(args) = own {
            let login = TerminalLogin {
                args: args.iter().map(|arg| (*arg).to_owned()).collect(),
                alone: true,
                ..TerminalLogin::default()
            };
            logins.insert(id.clone(), login);
        } else if terminal {
            let login = TerminalLogin::read(method)?;
            description = description.or_else(|| Some(login.args.join(" ")));
            logins.insert(id.clone(), login);
        }
        Some(AuthMethod {
            id,
            name: string(method, "name")?,
            description: description.filter(|text| !text.is_empty()),
            signed_in: None,
            terminal,
        })
    });
    (methods.collect(), logins)
}

pub(crate) fn state_of(status: &Value) -> AuthState {
    match status["state"].as_str() {
        Some("authenticated" | "not_required") => AuthState::Ok,
        Some("unauthenticated") => AuthState::Required,
        _ => AuthState::Unknown,
    }
}

pub(crate) fn antigravity_plan(answer: &Value) -> Option<String> {
    let tier = &answer["_meta"]["antigravity"]["tier"];
    let name = tier["name"].as_str()?.trim();
    if name.is_empty() || name.len() > 128 || name.contains(|c: char| c.is_control() || c == '@') {
        return None;
    }
    let multiple = match tier["id"].as_str() {
        Some("g1-ultra-lite-tier") => "5x",
        Some("g1-ultra-tier") => "20x",
        _ => return Some(name.to_owned()),
    };
    if name.contains(multiple) {
        Some(name.to_owned())
    } else {
        Some(format!("{name} · {multiple}"))
    }
}

/// The accounts of an `auth/status` answer. They are for display and are never logged.
fn describe(status: &Value, auth: &mut AgentAuth, dialect: Dialect) {
    let accounts: Vec<_> = array(&status["accounts"]).collect();
    let active = |account: &&&Value| account["active"] == true;
    let mut used: Vec<_> = accounts.iter().filter(active).copied().collect();
    if used.is_empty() {
        used = accounts;
    }
    let labels: Vec<_> = used.iter().filter_map(|a| string(a, "label")).collect();
    if !labels.is_empty() {
        auth.account = Some(labels.join(" · "));
    }
    if dialect == Dialect::Antigravity {
        // A label-only status must not erase the current login --status result.
        // Conflicting reports cannot identify the account for a team write.
        let mut emails = used.iter().filter_map(|account| {
            account["email"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
        if let Some(email) = emails.next() {
            let conflicts = |other: &str| !other.eq_ignore_ascii_case(email);
            if auth.email.as_deref().is_some_and(conflicts) || emails.any(conflicts) {
                auth.email = None;
            } else if used.len() == 1 && used[0]["active"] != false {
                auth.email = Some(email.to_owned());
            }
        }
    } else {
        auth.email = used.iter().find_map(|account| string(account, "email"));
    }
}

impl AcpAgent {
    pub(super) async fn sign_in(&self, method: &str) -> Result<SignIn> {
        let runtime = self.runtime(None).await?;
        let Some(login) = runtime.terminal_logins.get(method).cloned() else {
            runtime.connection.authenticate(method).await?;
            return Ok(SignIn::finished());
        };
        let mut spec = self.resolved_spec()?;
        if login.alone {
            spec.args.clear();
        }
        spec.args.extend(login.args.iter().map(Into::into));
        for (key, value) in login.env {
            // Windows ignores case in environment keys.
            spec.env
                .retain(|own, _| !cfg!(windows) || !own.eq_ignore_ascii_case(&key));
            spec.env.insert(key.into(), value.into());
        }
        let title = self.name.clone();
        let runtime = Arc::downgrade(&runtime);
        let prompt = SignInPrompt {
            message: Some("Finish signing in in the terminal window".into()),
            terminal: true,
            ..SignInPrompt::default()
        };
        Ok(SignIn::waiting(prompt, async move {
            let done = terminal::run(spec, &title).await;
            let done = done
                .map_err(|error| AgentError::new(ErrorCode::AgentUnavailable, error.to_string()))?;
            if !done {
                return Err(AgentError::new(
                    ErrorCode::AuthRequired,
                    format!("{title} closed without a sign-in"),
                ));
            }
            // The next use starts the agent again, which then reads the new sign-in. One that
            // still has conversations keeps running.
            if let Some(runtime) = runtime.upgrade() {
                runtime.forget_prepared().await;
                let connection = &runtime.connection;
                connection.set_auth(AuthState::Unknown);
                if connection.unused() {
                    connection.stop().await;
                }
            }
            Ok(())
        }))
    }

    pub(super) fn shown_folder(&self) -> Option<String> {
        self.folder
            .as_ref()
            .map(|folder| folder.display().to_string())
    }

    /// The agent's program for a command of its own. Those find the account folder only through
    /// the user's folder, which they take from the environment.
    pub(super) fn command(&self, spec: &SpawnSpec) -> SpawnSpec {
        let mut spec = spec.clone();
        spec.args.clear();
        let home = self.folder.as_deref().filter(|_| self.added);
        if let Some(home) = home.and_then(Path::parent) {
            for variable in ["HOME", "USERPROFILE"] {
                spec.env.insert(variable.into(), home.into());
            }
        }
        spec
    }

    /// Who is signed in, as the agent's own command says. `None` when it has none or failed.
    pub(super) async fn read_identity(
        &self,
        spec: Option<&SpawnSpec>,
    ) -> Option<(AuthState, Option<String>)> {
        let args = self.dialect.identity_command()?;
        let mut spec = self.command(spec?);
        spec.args = args.iter().map(Into::into).collect();
        // It would open a window for an update of itself.
        #[cfg(windows)]
        spec.env
            .insert("AGY_CLI_DISABLE_AUTO_UPDATE".into(), "true".into());
        let deadline = Duration::from_secs(10);
        let output = arco_agent_api::process::run(spec, deadline).await.ok()?;
        let said = format!("{}\n{}", output.stdout, output.stderr);
        if output.status.success() {
            Some((AuthState::Ok, email_in(&said)))
        } else {
            said.contains("not signed in")
                .then_some((AuthState::Required, None))
        }
    }

    /// Antigravity teams bind writes to the currently reported identity. A successful
    /// session/list alone cannot confirm that a previous sign-in is still in use.
    pub(super) fn remember_email(&self, auth: &mut AgentAuth) {
        if self.dialect == Dialect::Antigravity {
            return;
        }
        let mut known = self.email.lock().unwrap();
        if auth.state != AuthState::Ok {
            *known = None;
        } else if auth.email.is_some() {
            known.clone_from(&auth.email);
        } else {
            auth.email.clone_from(&known);
        }
    }

    /// Signs an added agent out. The agent's own `logout` could reach past the folder to the
    /// sign-in that the system keeps for the harness's own agent, so only the file goes.
    async fn forget_sign_in(&self, folder: &Path) -> Result<()> {
        // A program that still runs could write its sign-in back.
        self.shutdown().await;
        for file in self.dialect.sign_in_files() {
            match std::fs::remove_file(folder.join(file)) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(AgentError::new(ErrorCode::Internal, error.to_string()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(super) async fn log_out(&self) -> Result<()> {
        if let Some(folder) = self.folder.as_deref().filter(|_| self.added) {
            return self.forget_sign_in(folder).await;
        }
        let runtime = self.runtime(None).await?;
        if !runtime.capabilities.logout {
            return Err(AgentError::new(
                ErrorCode::BadRequest,
                "This agent has no way to sign out",
            ));
        }
        let reply = runtime.connection.call("logout", json!({})).await;
        reply.map_err(agent_error)?;
        runtime.connection.set_auth(AuthState::Required);
        Ok(())
    }

    pub(super) async fn read_auth_status(&self, runtime: &Runtime, auth: &mut AgentAuth) {
        if runtime.capabilities.auth_status {
            let status = runtime.connection.call("auth/status", json!({}));
            if let Ok(Ok(status)) = tokio::time::timeout(Duration::from_secs(5), status).await {
                runtime.connection.set_auth(state_of(&status));
                describe(&status, auth, self.dialect);
            }
        }
    }
}

/// A status that names different addresses cannot confirm which sign-in is active.
fn email_in(text: &str) -> Option<String> {
    let mut emails = text.split_whitespace().filter_map(|word| {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric());
        let (user, domain) = word.split_once('@')?;
        (!user.is_empty() && domain.contains('.') && !domain.contains('@')).then_some(word)
    });
    let email = emails.next()?;
    emails
        .all(|other| other.eq_ignore_ascii_case(email))
        .then(|| email.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_added_agent_keeps_to_its_own_folder() {
        assert_eq!(
            email_in("Signed in as a.b@example.com (Google OAuth).\n").as_deref(),
            Some("a.b@example.com")
        );
        assert_eq!(email_in("Signed in with an API key @ Google"), None);
        let account = tempfile::tempdir().unwrap();
        let folder = account.path().join(".gemini");
        let mut spec = SpawnSpec::new("agy");
        spec.args = vec!["acp".into(), "--gemini-dir".into()];
        let id = "antigravity-0123456789abcdef";
        let agent =
            |added| AcpAgent::new(id, "Work", spec.clone()).with_folder(folder.clone(), added);
        let command = agent(true).command(&spec);
        assert!(command.args.is_empty());
        assert_eq!(command.env[std::ffi::OsStr::new("HOME")], account.path());
        assert!(agent(false).command(&spec).env.is_empty());
    }

    #[tokio::test]
    async fn signing_an_added_agent_out_removes_only_its_own_sign_in() {
        let account = tempfile::tempdir().unwrap();
        let folder = account.path().join(".gemini");
        std::fs::create_dir_all(folder.join("antigravity-cli")).unwrap();
        let file = folder.join("antigravity-cli/antigravity-oauth-token");
        let settings = folder.join("antigravity-cli/settings.json");
        std::fs::write(&file, "{}").unwrap();
        std::fs::write(&settings, "{}").unwrap();
        // The program is not there, so nothing could be asked to sign out.
        let spec = SpawnSpec::new(account.path().join("missing"));
        let id = "antigravity-0123456789abcdef";
        let agent = AcpAgent::new(id, "Work", spec.clone()).with_folder(folder.clone(), true);
        assert!(agent.forget_account().await);
        agent.log_out().await.unwrap();
        assert!(!file.exists() && settings.exists());
        agent.log_out().await.unwrap();
        std::fs::write(&file, "{}").unwrap();
        let own = AcpAgent::new("antigravity", "Antigravity", spec).with_folder(folder, false);
        let seen = |state, email: Option<&str>| {
            let mut auth = AgentAuth {
                state,
                email: email.map(Into::into),
                ..AgentAuth::default()
            };
            own.remember_email(&mut auth);
            auth.email
        };
        assert_eq!(seen(AuthState::Ok, None), None);
        assert_eq!(
            seen(AuthState::Ok, Some("a@b.test")).as_deref(),
            Some("a@b.test")
        );
        assert_eq!(seen(AuthState::Ok, None), None);
        assert_eq!(seen(AuthState::Required, None), None);
        assert_eq!(seen(AuthState::Ok, None), None);
        assert!(own.log_out().await.is_err());
        assert!(file.exists());
    }

    #[test]
    fn terminal_methods_keep_their_command_and_never_choose_the_code_that_runs() {
        let offered = json!({"authMethods": [
            {"id": "browser", "name": "Browser"},
            {"id": "tui", "name": "Terminal", "type": "terminal", "args": ["auth", "login"], "env": {"LOGIN": "1"}},
            {"id": "path", "name": "Path", "type": "terminal", "env": {"Path": "C:/x"}},
            {"id": "proxy", "name": "Proxy", "type": "terminal", "env": {"https_proxy": "x"}},
            {"id": "bad", "name": "Bad", "type": "terminal", "args": [1]},
        ]});
        let (methods, logins) = super::methods(&offered, Dialect::of("gemini"));
        let ids: Vec<_> = methods.iter().map(|method| method.id.as_str()).collect();
        assert_eq!(ids, ["browser", "tui"]);
        assert!(!methods[0].terminal && methods[1].terminal);
        assert_eq!(methods[1].description.as_deref(), Some("auth login"));
        assert_eq!(logins["tui"].args, ["auth", "login"]);
        assert_eq!(logins.len(), 1);

        // goose names a command for the user to run instead of a sign-in of its own.
        let offered = json!({"authMethods": [{"id": "goose-provider", "name": "Configure"}]});
        let (methods, logins) = super::methods(&offered, Dialect::of("goose"));
        assert!(methods[0].terminal && logins["goose-provider"].alone);
        assert_eq!(logins["goose-provider"].args, ["configure"]);
    }

    #[test]
    fn antigravity_plans_do_not_repeat_the_multiplier_or_include_an_address() {
        let plan = |name: &str| {
            antigravity_plan(&json!({"_meta": {"antigravity": {
                "tier": {"name": name, "id": "g1-ultra-lite-tier"}
            }}}))
        };
        for name in ["Google AI Ultra", "Google AI Ultra · 5x"] {
            assert_eq!(plan(name).as_deref(), Some("Google AI Ultra · 5x"));
        }
        assert_eq!(plan("Google AI Pro · one@example.test"), None);
    }

    #[test]
    fn antigravity_keeps_a_current_login_but_refuses_conflicting_accounts() {
        assert_eq!(email_in("one@example.test or two@example.test"), None);
        let mut auth = AgentAuth {
            email: Some("one@example.test".into()),
            ..AgentAuth::default()
        };
        let status = json!({"accounts": [{"active": true, "label": "Google AI Pro"}]});
        describe(&status, &mut auth, Dialect::Antigravity);
        assert_eq!(auth.email.as_deref(), Some("one@example.test"));
        let other = json!({"accounts": [{"active": true, "email": "two@example.test"}]});
        describe(&other, &mut auth, Dialect::Antigravity);
        assert_eq!(auth.email, None);
        describe(&other, &mut auth, Dialect::Antigravity);
        assert_eq!(auth.email.as_deref(), Some("two@example.test"));
        let ambiguous = json!({"accounts": [
            {"active": true, "email": "one@example.test"},
            {"active": true, "email": "two@example.test"}
        ]});
        describe(&ambiguous, &mut auth, Dialect::Antigravity);
        assert_eq!(auth.email, None);
    }

    #[test]
    fn the_accounts_in_use_are_shown() {
        let status = json!({"state": "authenticated", "accounts": [
            {"label": "Vertex AI"},
            {"label": "Pro", "active": true, "email": "me@example.test"},
        ]});
        let mut auth = AgentAuth::default();
        describe(&status, &mut auth, Dialect::Standard);
        assert_eq!(auth.account.as_deref(), Some("Pro"));
        assert_eq!(auth.email.as_deref(), Some("me@example.test"));
        assert_eq!(state_of(&status), AuthState::Ok);
        assert_eq!(state_of(&json!({"state": "_new"})), AuthState::Unknown);
    }
}
