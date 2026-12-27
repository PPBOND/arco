//! SSH preferences contain login choices only. Secrets belong to the core's
//! Windows credential store, never to this model or a preference patch.
use arco_ssh_terminal::{Authentication, Host};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Login {
    Key(Option<String>),
    Password(bool),
}
impl Login {
    pub fn read(raw: &Value) -> Option<Self> {
        match raw["auth"].as_str()? {
            "private_key" => Some(Self::Key(
                raw["identity"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            )),
            "password" => Some(Self::Password(raw["remember"] == true)),
            _ => None,
        }
    }
    pub fn value(&self) -> Value {
        match self {
            Self::Key(Some(identity)) => json!({"auth":"private_key","identity":identity}),
            Self::Key(None) => json!({"auth":"private_key"}),
            Self::Password(true) => json!({"auth":"password","remember":true}),
            Self::Password(false) => json!({"auth":"password"}),
        }
    }
    pub fn direct(&self) -> bool {
        !matches!(self, Self::Password(false))
    }
    pub fn authentication(&self) -> Authentication {
        match self {
            Self::Key(_) => Authentication::PrivateKey,
            Self::Password(_) => Authentication::Password,
        }
    }
    pub fn identity(&self) -> Option<&str> {
        match self {
            Self::Key(value) => value.as_deref(),
            _ => None,
        }
    }
    pub fn remember(&self) -> bool {
        matches!(self, Self::Password(true))
    }
}

#[derive(Default)]
pub(crate) struct Book {
    pub recent: Vec<String>,
    logins: Vec<(String, Login)>,
}
impl Book {
    pub fn read(prefs: &Value) -> Self {
        let mut seen = HashSet::new();
        let recent = prefs["sshRecent"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 255 && seen.insert(*s))
            .take(6)
            .map(str::to_owned)
            .collect();
        let mut logins: Vec<_> = prefs["sshLogins"]
            .as_object()
            .into_iter()
            .flatten()
            .rev()
            .filter(|(target, _)| !target.is_empty() && target.len() <= 255)
            .filter_map(|(target, value)| Login::read(value).map(|login| (target.clone(), login)))
            .take(32)
            .collect();
        logins.reverse();
        Self { recent, logins }
    }
    pub fn login(&self, target: &str) -> Option<&Login> {
        self.logins
            .iter()
            .find(|(key, _)| key == target)
            .map(|(_, login)| login)
    }
    pub fn remember(&mut self, target: &str, login: Login) {
        self.recent.retain(|key| key != target);
        self.recent.insert(0, target.to_owned());
        self.recent.truncate(6);
        self.logins.retain(|(key, _)| key != target);
        self.logins.push((target.to_owned(), login));
        if self.logins.len() > 32 {
            self.logins.remove(0);
        }
    }
    pub fn forget(&mut self, target: &str) {
        self.recent.retain(|key| key != target);
        self.logins.retain(|(key, _)| key != target);
    }
    pub fn patch(&self) -> [(&'static str, Value); 2] {
        [
            ("sshRecent", json!(self.recent)),
            (
                "sshLogins",
                Value::Object(
                    self.logins
                        .iter()
                        .map(|(target, login)| (target.clone(), login.value()))
                        .collect(),
                ),
            ),
        ]
    }
}

pub(crate) struct Row {
    pub target: String,
    pub detail: String,
    pub typed: bool,
    pub removable: bool,
}
pub(crate) fn rows(query: &str, hosts: &[Host], recent: &[String]) -> Vec<Row> {
    let typed = query.trim();
    let needle = typed.to_lowercase();
    let details: HashMap<_, _> = hosts
        .iter()
        .map(|host| (host.alias.as_str(), host.detail.as_str()))
        .collect();
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    // Enter defaults to the exact target even when an earlier recent host also matches.
    let exact = (!typed.is_empty() && !typed.chars().any(char::is_whitespace)).then_some(typed);
    for target in exact
        .into_iter()
        .chain(recent.iter().map(String::as_str))
        .chain(hosts.iter().map(|host| host.alias.as_str()))
    {
        if !seen.insert(target) {
            continue;
        }
        let detail = details.get(target).copied();
        if target == typed
            || needle.is_empty()
            || target.to_lowercase().contains(&needle)
            || detail.is_some_and(|s| s.to_lowercase().contains(&needle))
        {
            let manual = target == typed && detail.is_none() && !recent.iter().any(|s| s == target);
            result.push(Row {
                target: target.into(),
                detail: detail.unwrap_or_default().into(),
                typed: manual,
                removable: !manual && detail.is_none(),
            });
        }
    }
    result
}

#[derive(Default)]
pub(crate) struct Picker {
    pub open: bool,
    pub form: Option<String>,
    pub query: String,
    pub active: usize,
    pub epoch: u64,
    pub hosts: Vec<Host>,
    pub loaded: bool,
    pub native_pending: bool,
    pub focus: bool,
    pub error: String,
    pub book: Book,
    pub pointer: Option<(f32, f32)>,
    pub input: Option<cpui::Response>,
    pub opening: bool,
    pub empty_height: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choices_strip_unknown_fields_and_keep_secrets_out_of_patches() {
        let prefs = json!({"sshRecent":["a",4,"b"],"sshLogins": {
            "a":{"auth":"password","remember":true,"password":"must not persist"},
            "b":{"auth":"private_key","identity":"C:/key","password":"must not persist"},
            "bad":{"auth":"other"}}});
        let mut book = Book::read(&prefs);
        assert!(book.login("a").unwrap().direct());
        assert_eq!(book.login("b").unwrap().identity(), Some("C:/key"));
        assert!(book.login("bad").is_none());
        book.remember("c", Login::Password(false));
        assert!(!book.login("c").unwrap().direct());
        assert_eq!(book.recent, ["c", "a", "b"]);
        let patch = book.patch();
        assert_eq!(patch[1].1["a"], json!({"auth":"password","remember":true}));
        assert!(!patch[1].1.to_string().contains("must not persist"));
        book.forget("b");
        assert!(book.login("b").is_none());
        assert!(!book.recent.iter().any(|target| target == "b"));
    }
    #[test]
    fn recent_and_login_caps_evict_old_choices_in_insertion_order() {
        let mut book = Book::default();
        for i in 0..40 {
            book.remember(&format!("host-{i}"), Login::Key(None));
        }
        assert_eq!(book.recent.len(), 6);
        assert_eq!(book.logins.len(), 32);
        assert_eq!(book.logins[0].0, "host-8");
        book.remember("host-8", Login::Key(Some("C:/key".into())));
        book.remember("last", Login::Password(true));
        assert!(book.login("host-9").is_none());
        let saved = Value::Object(
            book.patch()
                .into_iter()
                .map(|(k, v)| (k.into(), v))
                .collect(),
        );
        let restored = Book::read(&serde_json::from_str::<Value>(&saved.to_string()).unwrap());
        assert_eq!(restored.logins, book.logins);
    }
    #[test]
    fn restore_counts_only_distinct_recent_hosts_and_recognized_logins() {
        let mut prefs = json!({"sshRecent":["", "a", "a", "b", "c", "d", "e", "f", "g"]});
        for i in 0..33 {
            prefs["sshLogins"][format!("host-{i}")] = json!({"auth":"private_key"});
        }
        prefs["sshLogins"]["unknown"] = json!({"auth":"unknown"});
        let book = Book::read(&prefs);
        assert_eq!(book.recent, ["a", "b", "c", "d", "e", "f"]);
        assert_eq!(book.logins.len(), 32);
        assert_eq!(book.logins.first().unwrap().0, "host-1");
        assert_eq!(book.logins.last().unwrap().0, "host-32");
    }

    #[test]
    fn exact_target_precedes_partial_matches_without_losing_its_origin() {
        let recent = vec!["nas-backup".into(), "nas".into()];
        let hosts = [Host {
            alias: "nas".into(),
            detail: "user@nas".into(),
        }];
        let found = rows(" nas ", &hosts, &recent);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].target, "nas");
        assert_eq!(found[0].detail, "user@nas");
        assert!(!found[0].typed && !found[0].removable);
        assert_eq!(found[1].target, "nas-backup");
        let recent_only = rows("nas", &[], &recent);
        assert_eq!(recent_only[0].target, "nas");
        assert!(!recent_only[0].typed && recent_only[0].removable);
    }

    #[test]
    fn hosts_merge_recent_first_filter_details_and_only_forget_own_records() {
        let hosts = vec![
            Host {
                alias: "nas".into(),
                detail: "user@Server:23".into(),
            },
            Host {
                alias: "other".into(),
                detail: String::new(),
            },
        ];
        let recent = vec!["personal".into(), "nas".into(), "personal".into()];
        let found = rows("", &hosts, &recent);
        assert_eq!(
            found
                .iter()
                .map(|row| row.target.as_str())
                .collect::<Vec<_>>(),
            ["personal", "nas", "other"]
        );
        assert!(found[0].removable);
        assert!(!found[1].removable);
        let found = rows("SERVER", &hosts, &recent);
        assert!(found[0].typed);
        assert_eq!(found[1].target, "nas");
        assert!(rows("not a target", &hosts, &recent).is_empty());
    }
}
