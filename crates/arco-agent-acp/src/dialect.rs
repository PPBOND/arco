//! Where one ACP agent departs from the protocol. The rest of the crate asks for a behaviour here
//! instead of comparing agent names. Only an agent's own history files are matched by the agent.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dialect {
    Standard,
    Antigravity,
    Dario,
    Devin,
    Goose,
    Kiro,
    Magpie,
}

impl Dialect {
    pub fn of(agent: &str) -> Self {
        match arco_proto::harness_of(agent) {
            "antigravity" => Self::Antigravity,
            "dario" => Self::Dario,
            "devin" => Self::Devin,
            "goose" => Self::Goose,
            "kiro" => Self::Kiro,
            "magpie" => Self::Magpie,
            _ => Self::Standard,
        }
    }

    /// The handshake reports the version of the CLI. Elsewhere it can be that of an adapter.
    pub fn handshake_version(self) -> bool {
        self == Self::Antigravity
    }

    /// Takes input during a turn from this version on, without announcing it.
    pub fn steers(self, version: Option<&str>) -> bool {
        self == Self::Antigravity && version.is_some_and(agy_supports_steering)
    }

    /// Input during a turn goes through Antigravity's own call, which names that turn.
    pub fn steers_by_turn(self) -> bool {
        self == Self::Antigravity
    }

    /// Every process signs in again, and the agent's own command tells whether that can work.
    pub fn signs_in_per_process(self) -> bool {
        self == Self::Devin
    }

    /// Reports a lost or restored sign-in while it runs.
    pub fn reports_auth(self) -> bool {
        matches!(self, Self::Devin | Self::Dario)
    }

    /// Only a session can tell its options, and Arco asks for them before the user does.
    pub fn prepares_options(self) -> bool {
        self == Self::Antigravity
    }

    /// Worth starting while the user still writes the first message.
    pub fn starts_early(self) -> bool {
        matches!(self, Self::Antigravity | Self::Dario)
    }

    /// Lists its options without a session.
    pub fn lists_options(self) -> bool {
        matches!(self, Self::Dario | Self::Magpie)
    }

    /// The command that a sign-in method only tells the user to run.
    pub fn sign_in_command(self, method: &str) -> Option<&'static [&'static str]> {
        (self == Self::Goose && method == "goose-provider").then_some(&["configure"])
    }

    /// The command that prints who is signed in.
    pub fn identity_command(self) -> Option<&'static [&'static str]> {
        (self == Self::Antigravity).then_some(&["login", "--status"])
    }

    /// Where a sign-in is in the account folder of an added agent.
    pub fn sign_in_files(self) -> &'static [&'static str] {
        match self {
            Self::Antigravity => &[
                "antigravity-cli/antigravity-oauth-token",
                "antigravity-cli/jetski-standalone-oauth-token",
            ],
            _ => &[],
        }
    }

    /// Takes a permission preset when a session starts or resumes, and not later.
    pub fn presets_permissions(self) -> bool {
        self == Self::Kiro
    }

    /// Replays the messages of a session before it answers the request that loads it.
    pub fn replays_while_loading(self) -> bool {
        self == Self::Goose
    }
}

fn agy_supports_steering(version: &str) -> bool {
    let mut parts = version.trim().trim_start_matches('v').split('.');
    let mut part = || parts.next()?.parse::<u32>().ok();
    matches!((part(), part(), part()), (Some(a), Some(b), Some(c)) if (a,b,c) >= (1,5,15))
}

#[test]
fn agy_steering_needs_a_supported_cli() {
    for version in ["1.5.15", "1.5.30", "1.6.0", "2.0.0"] {
        assert!(agy_supports_steering(version));
    }
    for version in ["", "unknown", "1.5.14", "1.5.15-beta", "1.5"] {
        assert!(!agy_supports_steering(version));
    }
}
