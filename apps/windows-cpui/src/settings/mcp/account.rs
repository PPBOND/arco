//! Whether each agent is signed in to a server, as its own program says. The program runs on the
//! host and also does the signing in, so that a token never passes through Arco.
use super::*;
use crate::application::Refusal;
use arco_proto::rpc::{McpAccountResult, McpAccountState as State, McpSignInResult};

pub(super) struct Account {
    server: McpServer,
    pub agent: String,
    pub state: State,
    /// The tools that the agent sees, where it lists them.
    pub tools: Vec<String>,
    work: Option<Work>,
    /// Sign-ins that the user gave up before the host had named them.
    given_up: Vec<Asked<McpSignInResult>>,
    /// Where to sign in, while the agent waits for the user.
    pub page: Option<String>,
    /// The host's name for that sign-in.
    waiting: Option<String>,
    pub error: Option<String>,
}

enum Work {
    /// Not sent yet.
    Wanted(Act),
    /// The agent's program is on its way to the page.
    Begin(Asked<McpSignInResult>),
    /// Ends with what the agent then says.
    Report(Act, Asked<McpAccountResult>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Act {
    Look,
    SignIn,
    SignOut,
}

impl Account {
    pub fn is_for(&self, server: &McpServer, agent: &str) -> bool {
        self.agent == agent && same(&self.server, server)
    }

    pub fn act(&self) -> Option<Act> {
        self.work.as_ref().map(|work| match work {
            Work::Wanted(act) | Work::Report(act, _) => *act,
            Work::Begin(_) => Act::SignIn,
        })
    }

    fn changing(&self) -> bool {
        !self.given_up.is_empty() || self.act().is_some_and(|act| act != Act::Look)
    }

    fn poll(&mut self, app: &mut Conversation, steps: &mut Vec<Step>) {
        self.given_up.retain_mut(|asked| {
            let begun = asked.poll();
            let id = begun.as_ref().and_then(|begun| begun.as_ref().ok());
            steps.extend(id.map(|begun| Step::Cancel(begun.id.clone())));
            begun.is_none()
        });
        let act = self.act();
        let done = match &mut self.work {
            None => return,
            Some(Work::Wanted(act)) => {
                let params = json!({"agentId": self.agent, "server": self.server});
                self.work = Some(match act {
                    Act::Look => Work::Report(Act::Look, app.ask("agents.mcpAccount", params)),
                    Act::SignIn => Work::Begin(app.ask("agents.mcpSignIn", params)),
                    Act::SignOut => {
                        Work::Report(Act::SignOut, app.ask("agents.mcpSignOut", params))
                    }
                });
                return;
            }
            Some(Work::Begin(asked)) => match asked.poll() {
                None => return,
                Some(Ok(McpSignInResult { id, page, opened })) => {
                    // The program opened the page where it runs, which can be another computer.
                    let open = !opened || app.remote_files();
                    if let Some(page) = page.clone().filter(|_| open) {
                        steps.push(Step::SignIn(page));
                    }
                    self.page = page;
                    let end = app.ask("agents.mcpSignInEnd", json!({"id": id}));
                    self.waiting = Some(id);
                    self.work = Some(Work::Report(Act::SignIn, end));
                    return;
                }
                Some(Err(refusal)) => Err(refusal),
            },
            Some(Work::Report(act, asked)) => {
                let act = *act;
                let Some(done) = asked.poll() else { return };
                if act == Act::SignIn
                    && let Err(refusal) = &done
                    && let Some(asked) = self.ask_again(app, refusal)
                {
                    self.work = Some(Work::Report(act, asked));
                    return;
                }
                done
            }
        };
        let name = self.server.name.as_str();
        match done {
            Ok(report) => {
                match act {
                    Some(Act::SignIn) if report.state == State::SignedOut => {
                        let failed = assets::t("signin.failed");
                        steps.push(Step::Failed([name, failed].join(" · ")));
                        self.error = Some(failed.to_owned());
                    }
                    Some(Act::Look) | None => {}
                    // The agent has another account now.
                    _ => steps.push(Step::Restart(name.to_owned())),
                }
                self.state = report.state;
                self.tools = report.tools;
            }
            Err(refusal) => {
                let what = match act {
                    Some(Act::SignIn) => assets::t("signin.failed"),
                    Some(Act::SignOut) => assets::t("agents.signOut"),
                    _ => "",
                };
                if !what.is_empty() {
                    let words = [name, what, &*refusal.message];
                    steps.push(Step::Failed(words.join(" · ")));
                }
                self.error = Some(refusal.message);
            }
        }
        self.rest();
    }

    /// Asks again how a sign-in ended when that was not told. It goes on while the connection is
    /// down, and the host can say its end later. A host that does not know it any more, as after a
    /// restart, leaves that to the agent.
    fn ask_again(
        &mut self,
        app: &mut Conversation,
        refusal: &Refusal,
    ) -> Option<Asked<McpAccountResult>> {
        let known = match &*refusal.code {
            "delivery_unknown" => self.waiting.as_ref(),
            "bad_request" if self.waiting.is_some() => None,
            _ => return None,
        };
        if let Some(id) = known {
            return Some(app.ask("agents.mcpSignInEnd", json!({"id": id})));
        }
        self.waiting = None;
        let params = json!({"agentId": self.agent, "server": self.server});
        Some(app.ask("agents.mcpAccount", params))
    }

    fn rest(&mut self) {
        self.work = None;
        self.page = None;
        self.waiting = None;
    }
}

#[derive(Default)]
pub(super) struct Accounts(Vec<Account>);

impl Accounts {
    pub fn get(&self, server: &McpServer, agent: &str) -> Option<&Account> {
        self.0.iter().find(|account| account.is_for(server, agent))
    }

    pub fn of(&self, server: &McpServer) -> impl Iterator<Item = &Account> {
        self.0
            .iter()
            .filter(move |account| same(&account.server, server))
    }

    pub fn signing_in(&self) -> bool {
        let mut accounts = self.0.iter();
        accounts.any(|account| account.act() == Some(Act::SignIn))
    }

    /// Whether an agent is getting another account, or the host still has to hear that it is not.
    pub fn changing(&self) -> bool {
        self.0.iter().any(Account::changing)
    }

    /// A disabled server or a different configuration folder needs a fresh account lookup.
    pub fn sync(&mut self, targets: &[Target], moved: bool) {
        self.0.retain(|account| {
            account.changing()
                || !moved
                    && targets.iter().any(|target| {
                        target.id == account.agent
                            && target
                                .servers
                                .iter()
                                .any(|s| s.enabled && same(s, &account.server))
                    })
        })
    }

    pub fn poll(&mut self, app: &mut Conversation, steps: &mut Vec<Step>) {
        for account in &mut self.0 {
            account.poll(app, steps);
        }
    }

    /// Asks for something, unless the same agent is still busy with this server.
    pub fn start(&mut self, server: &McpServer, agent: &str, act: Act) {
        let mut known = self.0.iter();
        let at = known.position(|account| account.is_for(server, agent));
        let at = at.unwrap_or_else(|| {
            self.0.push(Account {
                server: server.clone(),
                agent: agent.to_owned(),
                state: State::Unknown,
                tools: Vec::new(),
                work: None,
                given_up: Vec::new(),
                page: None,
                waiting: None,
                error: None,
            });
            self.0.len() - 1
        });
        let account = &mut self.0[at];
        if account.work.is_none() {
            account.error = None;
            account.work = Some(Work::Wanted(act));
        }
    }

    /// Gives up a sign-in, and names the one that the host has to end. One that the host has not
    /// named yet ends as soon as it does.
    pub fn cancel(&mut self, server: &McpServer, agent: &str) -> Option<String> {
        let mut accounts = self.0.iter_mut();
        let account = accounts.find(|account| account.is_for(server, agent))?;
        if let Some(Work::Begin(asked)) = account.work.take() {
            account.given_up.push(asked);
        }
        let id = account.waiting.take();
        account.rest();
        id
    }

    #[cfg(test)]
    pub fn sample(&mut self, server: &McpServer, agent: &str, state: State, page: Option<&str>) {
        self.0.retain(|account| !account.is_for(server, agent));
        let work = page.map(|_| {
            // Nothing arrives while the other end is held, as when the user takes a while.
            let (held, asked) = Asked::new();
            std::mem::forget(held);
            Work::Report(Act::SignIn, asked)
        });
        self.0.push(Account {
            server: server.clone(),
            agent: agent.to_owned(),
            state,
            tools: Vec::new(),
            work,
            given_up: Vec::new(),
            page: page.map(str::to_owned),
            waiting: page.map(|_| "sample".to_owned()),
            error: None,
        });
    }
}
