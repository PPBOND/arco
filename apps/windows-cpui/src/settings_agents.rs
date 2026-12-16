use super::*;
use arco_core::registry::{
    codex_profile_candidate, codex_profile_candidates, codex_profile_id, codex_profile_name,
    is_codex_profile,
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

const PICK_CODEX_HOME: &str = "settings-codex-folder";

pub(crate) struct ProfileChoice {
    pub id: String,
    pub name: String,
    pub home: PathBuf,
}

#[derive(Default)]
pub(crate) struct CodexProfiles {
    choices: Option<Vec<ProfileChoice>>,
    loading: Option<std::sync::mpsc::Receiver<(Vec<ProfileChoice>, bool)>>,
}

impl CodexProfiles {
    // Directory aliases and the current account must be resolved off the render thread.
    fn scan(&mut self, ui: &Ui<'_>, settings: &Value, picked: Option<PathBuf>) {
        // Only launch settings affect profile discovery. An unrelated preference
        // should never prevent an account from appearing in the picker.
        let settings = arco_proto::rpc::Settings {
            agents: serde_json::from_value(settings["agents"].clone()).unwrap_or_default(),
            ..Default::default()
        };
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        let wake = ui.waker();
        self.loading = Some(receive);
        let _ = std::thread::Builder::new()
            .name("codex-profiles".into())
            .spawn(move || {
                let mut paths = codex_profile_candidates(&settings);
                let mut invalid = false;
                if let Some(home) = picked {
                    if codex_profile_candidate(&settings, &home) {
                        paths.insert(0, home);
                    } else {
                        invalid = true;
                    }
                }
                let mut seen = BTreeSet::new();
                let choices = paths
                    .into_iter()
                    .filter_map(|home| {
                        let id = codex_profile_id(&home)?;
                        seen.insert(id.clone()).then(|| ProfileChoice {
                            id,
                            name: codex_profile_name(&home),
                            home,
                        })
                    })
                    .collect();
                if send.send((choices, invalid)).is_ok() {
                    wake.wake();
                }
            });
    }
}

#[derive(Debug)]
struct LaunchInputError {
    field: &'static str,
    line: usize,
    duplicate: bool,
}
impl LaunchInputError {
    fn message(&self) -> String {
        let line = assets::t("review.lines").replace("{lines}", &self.line.to_string());
        let hint = if self.duplicate {
            assets::t("custom.idTaken")
        } else {
            assets::t(match self.field {
                "settings.extraArgs" => "settings.extraArgsHint",
                _ => "settings.envHint",
            })
        };
        format!("{} · {line}: {hint}", assets::t(self.field))
    }
}
fn args(text: &str) -> Result<Vec<String>, LaunchInputError> {
    text.lines()
        .enumerate()
        .filter(|(_, arg)| !arg.is_empty())
        .map(|(index, arg)| {
            if arg.contains('\0') {
                Err(LaunchInputError {
                    field: "settings.extraArgs",
                    line: index + 1,
                    duplicate: false,
                })
            } else {
                Ok(arg.to_owned())
            }
        })
        .collect()
}
fn environment(text: &str) -> Result<BTreeMap<String, String>, LaunchInputError> {
    let mut values = BTreeMap::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let invalid = || LaunchInputError {
            field: "settings.env",
            line: index + 1,
            duplicate: false,
        };
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        if key.is_empty() || key != key.trim() || key.contains('\0') || value.contains('\0') {
            return Err(invalid());
        }
        if values.insert(key.to_owned(), value.to_owned()).is_some() {
            return Err(LaunchInputError {
                duplicate: true,
                ..invalid()
            });
        }
    }
    Ok(values)
}
/// A stacked label, input and hint, as the reference client's override form.
fn form_field(
    ui: &mut Ui<'_>,
    label: &'static str,
    hint: &'static str,
    input: impl FnOnce(&mut Ui<'_>),
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(assets::t(label))
            .text_size(13.)
            .font_medium()
            .line_height(20)
            .w_fill();
        input(ui);
        ui.text(assets::t(hint))
            .text_size(12.)
            .line_height(16)
            .muted()
            .w_fill();
    });
}
fn env_text(value: &Value) -> String {
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| value.as_str().map(|value| format!("{key}={value}")))
        .collect::<Vec<_>>()
        .join("\n")
}
fn slug(name: &str) -> String {
    let mut out = String::new();
    let mut separator = false;
    for ch in name.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            if separator && !out.is_empty() {
                out.push('-');
            }
            out.push(ch);
            separator = false;
        } else {
            separator = true;
        }
    }
    out
}
fn limit_percent(used_percent: f64, used: bool) -> u32 {
    let value = if used {
        used_percent
    } else {
        100. - used_percent
    };
    if value.is_finite() {
        value.clamp(0., 100.).round() as u32
    } else {
        0
    }
}
// Return the label and the half-open interval over which rounding keeps it unchanged.
fn limit_bucket(ms: i64) -> (&'static str, i64, i64, i64) {
    let minutes = (ms.saturating_add(30_000) / 60_000).max(1);
    let hours = (minutes + 30) / 60;
    let (key, count, lower, upper) = if minutes < 60 {
        ("time.minutes", minutes, minutes, minutes + 1)
    } else if hours < 24 {
        (
            "time.hours",
            hours,
            (hours * 60 - 30).max(60),
            hours * 60 + 30,
        )
    } else {
        let days = (hours + 12) / 24;
        (
            "time.days",
            days,
            ((days * 24 - 12) * 60 - 30).max(1410),
            (days * 24 + 12) * 60 - 30,
        )
    };
    let first = |m: i64| m.saturating_mul(60_000).saturating_sub(30_000);
    (
        key,
        count,
        if minutes == 1 { 1 } else { first(lower) },
        first(upper),
    )
}
fn limit_span(ms: i64) -> String {
    let (key, count, ..) = limit_bucket(ms);
    assets::t(key).replace("{n}", &count.to_string())
}

fn next_limit_change(age: Option<i64>, remaining: impl Iterator<Item = i64>) -> Option<u64> {
    let age_delay = age.map(|ms| {
        if ms < 60_000 {
            60_000_i64.saturating_sub(ms)
        } else {
            limit_bucket(ms).3.saturating_sub(ms)
        }
    });
    remaining
        .filter(|&ms| ms > 0)
        .map(|ms| ms - limit_bucket(ms).2 + 1)
        .chain(age_delay)
        .min()
        .map(|ms| ms.clamp(1, 86_400_000) as u64)
}
pub(crate) fn limit_reset(reset: Option<i64>, now: i64) -> String {
    match reset {
        None => String::new(),
        Some(reset) if reset <= now => assets::t("usage.reset").into(),
        Some(reset) => {
            assets::t("usage.resetsIn").replace("{time}", &limit_span(reset.saturating_sub(now)))
        }
    }
}

#[path = "settings_agents/tests.rs"]
#[cfg(test)]
mod tests;

#[path = "settings_agents/cards.rs"]
mod cards;
#[path = "settings_agents/custom.rs"]
mod custom;
#[path = "settings_agents/profiles.rs"]
mod profiles;
