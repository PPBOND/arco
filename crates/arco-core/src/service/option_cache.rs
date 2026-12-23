use super::{AgentOptionsResult, BTreeMap, Path, Result, internal};

/// Cached options are keyed by the agent's version and Arco's own, because an adapter can report
/// different options after Arco updates.
pub(super) fn options_version(agent: Option<&str>) -> Option<String> {
    Some(format!(
        "{} arco/{} picker/4",
        agent.unwrap_or("unknown"),
        env!("CARGO_PKG_VERSION")
    ))
}

pub(super) fn option_key(
    agent: &str,
    version: Option<&str>,
    cwd: Option<&Path>,
    selected: &BTreeMap<String, String>,
) -> Result<String> {
    serde_json::to_string(&(agent, version, cwd, selected)).map_err(internal)
}

pub(super) const CACHED_OPTIONS: usize = 128;

pub(super) type OptionKey = (
    String,
    Option<String>,
    Option<String>,
    BTreeMap<String, String>,
);

/// Stores options read for `key`. Every write of `state.json` copies this cache, so it stays
/// small: entries for another version of the same agent are never read again and go, and past
/// `CACHED_OPTIONS` entries others are dropped, to be read again from the agent when needed.
pub(super) fn cache_options(
    cache: &mut BTreeMap<String, AgentOptionsResult>,
    key: String,
    value: AgentOptionsResult,
) {
    if let Ok((agent, version, ..)) = serde_json::from_str::<OptionKey>(&key) {
        cache.retain(|stored, _| {
            serde_json::from_str::<OptionKey>(stored)
                .is_ok_and(|(other, other_version, ..)| other != agent || other_version == version)
        });
    }
    let added = usize::from(!cache.contains_key(&key));
    let excess = (cache.len() + added).saturating_sub(CACHED_OPTIONS);
    let dropped: Vec<_> = cache
        .keys()
        .filter(|stored| **stored != key)
        .take(excess)
        .cloned()
        .collect();
    for stored in dropped {
        cache.remove(&stored);
    }
    cache.insert(key, value);
}
