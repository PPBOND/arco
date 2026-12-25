//! Whether each agent is signed in to a server, as its own program says. The program runs on the
//! host and also does the signing in, so that a token never passes through Arco.
use super::*;
use arco_proto::rpc::{McpAccountResult, McpAccountState as State, McpSignInResult};

pub(super) struct Account {
    server: McpServer,
    pub agent: String,
    pub state: State,
    /// The tools that the agent sees, where it lists them.
    pub tools: Vec<String>,
    work: Option<Work>,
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

    fn poll(&mut self, app: &mut Conversation, steps: &mut Vec<Step>) {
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
                if done.is_ok() && act != Act::Look {
                    // The agent has another account now.
                    steps.push(Step::Restart(self.server.name.clone()));
                }
                done
            }
        };
        match done {
            Ok(report) => {
                self.state = report.state;
                self.tools = report.tools;
            }
            Err(refusal) => self.error = Some(refusal.message),
        }
        self.rest();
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

    /// Gives up a sign-in, and names the one that the host has to end.
    pub fn cancel(&mut self, server: &McpServer, agent: &str) -> Option<String> {
        let mut accounts = self.0.iter_mut();
        let account = accounts.find(|account| account.is_for(server, agent))?;
        let id = account.waiting.take()?;
        account.rest();
        Some(id)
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
            page: page.map(str::to_owned),
            waiting: page.map(|_| "sample".to_owned()),
            error: None,
        });
    }
}
