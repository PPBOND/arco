use super::{
    AgentError, ConfigCategory, Connection, ContentBlock, ErrorCode, Result, ThreadOpenResult,
    bad_request, estimate, internal, params,
};

pub(super) fn guard_model_id(db: &Connection, agent: &str, model: &str) -> Result<()> {
    let ambiguous = matches!(
        model.trim().to_ascii_lowercase().as_str(),
        "" | "default" | "auto" | "unknown" | "opus" | "sonnet" | "haiku" | "opusplan"
    );
    if ambiguous
        && db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM model_budget WHERE agent=? AND limit_tokens>0)",
                [agent],
                |row| row.get::<_, bool>(0),
            )
            .map_err(internal)?
    {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Choose a concrete model ID before sending under a model limit",
        ));
    }
    Ok(())
}

pub(super) fn check_model(
    db: &Connection,
    agent: &str,
    model: &str,
    limit: Option<u64>,
    extra: u64,
) -> Result<()> {
    if let Some(limit) = limit {
        db.execute(
            "INSERT INTO model_budget(agent,model,limit_tokens) VALUES(?,?,?)
                ON CONFLICT(agent, model) DO UPDATE
                SET limit_tokens=excluded.limit_tokens",
            params![agent, model, limit],
        )
        .map_err(internal)?;
    }
    guard_model_id(db, agent, model)?;
    let paused = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM model_budget LEFT JOIN model_policy USING(agent,model)
                WHERE agent=? AND model=? AND limit_tokens>0
                AND max(0,exposure-coalesce(baseline,0))+?>limit_tokens)",
            params![agent, model, extra],
            |row| row.get::<_, bool>(0),
        )
        .map_err(internal)?;
    if paused {
        return Err(AgentError::new(
            ErrorCode::Busy,
            "Model budget paused this send",
        ));
    }
    Ok(())
}

pub(super) fn warning_threshold(room: Option<u64>, context: u64, body: u64) -> Option<u64> {
    // Largest estimated submission still strictly below the warning, plus one.
    room.map(|remaining| {
        let fixed = context
            .saturating_add(64)
            .saturating_mul(3)
            .saturating_add(1024);
        if remaining <= fixed {
            return 0;
        }
        let per_request = (remaining - fixed - 1) / 3;
        (per_request * 4 / 5 + 1).saturating_sub(body)
    })
}

/// Share no more than the short ceiling without reliable capacity data.
/// A known window leaves a quarter (at least 16k, at most half for small
/// windows) for the provider, tools and reply. Both inputs have a 25% margin.
pub(super) fn handoff_capacity(
    ceiling: u64,
    window: Option<u64>,
    used: Option<u64>,
    body: u64,
) -> (u64, Option<u64>, u64) {
    let fallback = ceiling.min(arco_proto::conversation::SHORT_CONTEXT);
    let Some(window) = window.filter(|w| *w > 0) else {
        return (fallback, None, 0);
    };
    let reserve = window.div_ceil(4).max(16_000).min(window.div_ceil(2));
    let remaining = used.map(|u| window.saturating_sub(u));
    let room = remaining
        .unwrap_or(window / 2)
        .saturating_sub(reserve)
        .saturating_sub(64);
    let safe = (room / 5 * 4 + (room % 5) * 4 / 5).saturating_sub(body);
    (
        safe.min(if used.is_some() { ceiling } else { fallback }),
        remaining,
        reserve,
    )
}

pub(super) fn target_capacity(dest: &ThreadOpenResult, model: &str) -> (Option<u64>, Option<u64>) {
    let current = dest
        .options
        .iter()
        .find(|o| o.category == ConfigCategory::Model)
        .map(|o| o.current_value.as_str())
        .or(dest.thread.model.as_deref());
    // A switch can shrink the model window. Do not reuse another model's limit.
    if current.is_some_and(|m| m != model) {
        return (None, None);
    }
    let last = dest.usage.last_turn.as_ref();
    let window = last
        .and_then(|u| u.context_window)
        .or_else(|| dest.usage.total.as_ref().and_then(|u| u.context_window));
    let used = last
        .and_then(|u| u.context_used)
        .or_else(|| dest.usage.total.as_ref().and_then(|u| u.context_used));
    (window, used)
}

pub(super) fn occupancy(s: &ThreadOpenResult) -> Option<u64> {
    last_occupancy(&s.thread.agent_id, s.usage.last_turn.as_ref())
}

pub(super) fn last_occupancy(agent: &str, last: Option<&arco_proto::TokenUsage>) -> Option<u64> {
    let last = last?;
    if crate::history::is_claude(agent) {
        last.context_used
    } else {
        last.context_used.or(last.input)
    }
}

// Without a reliable request-count history use three requests per turn.
// The output allowance is tracked separately so measured usage replaces both.
pub(super) fn reserve_requests(context: u64, submitted: u64, requests: u64) -> Result<u64> {
    // Round the local estimate up by 25%. Native context is already in tokens.
    submitted
        .checked_add(submitted.div_ceil(4))
        .and_then(|n| context.checked_add(n))
        .and_then(|n| n.checked_add(64))
        .and_then(|n| n.checked_mul(requests))
        .filter(|n| *n <= i64::MAX as u64 - 1024)
        .ok_or_else(|| bad_request("Invalid usage counter"))
}

pub(super) fn reserve(context: u64, submitted: u64) -> Result<u64> {
    reserve_requests(context, submitted, 3)
}

pub(super) fn blocks(content: &[ContentBlock]) -> u64 {
    content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => estimate(text),
            ContentBlock::Image { .. } => 2048,
            ContentBlock::File { path, .. } => estimate(path),
        })
        .sum()
}
