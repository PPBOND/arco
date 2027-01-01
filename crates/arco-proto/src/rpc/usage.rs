use super::*;

// --- usage -------------------------------------------------------------------------------------

/// `usage.summary`: the tokens that the agents on this computer recorded, by period.
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export, optional_fields)]
pub struct UsageSummaryParams {
    /// Where each period starts in Unix milliseconds, then where the last one ends: 2 to 401
    /// ascending times. The caller takes them from its own calendar, so that a day has 23 or 25
    /// hours when the clocks change. Arco counts by the quarter of an hour.
    #[ts(type = "number[]")]
    pub bounds: Vec<i64>,
    /// Also split the rows by model and project. Default false.
    pub detail: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UsageSummary {
    /// By period, then by agent. A period without tokens has none.
    pub rows: Vec<UsageRow>,
    /// The agents whose records Arco can count, with or without tokens in these periods.
    pub agents: Vec<String>,
    /// Records are still being read, so there may be more tokens than `rows` say. Ask again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reading: Option<UsageReading>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UsageReading {
    pub done: u32,
    /// 0 until Arco knows how many records changed.
    pub total: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UsageRow {
    /// Which period, counted from 0.
    pub period: u32,
    pub agent_id: String,
    /// With `detail`: as the record names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    /// With `detail`: the project's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cwd: Option<String>,
    #[serde(flatten)]
    pub tokens: UsageTokens,
    /// With `detail`: the portion of the row with a public standard API price and enough data to apply it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub estimate: Option<UsageEstimate>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UsageEstimate {
    #[ts(type = "number")]
    pub tokens: u64,
    /// Billionths of a US dollar at public standard API rates.
    #[ts(type = "number")]
    pub usd_nanos: u64,
}

/// As in [`TokenUsage`], `input` includes `cached_input` and `output` includes `reasoning`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UsageTokens {
    /// Turns that agents started, child sessions included.
    #[ts(type = "number")]
    pub turns: u64,
    /// Requests to a model.
    #[ts(type = "number")]
    pub requests: u64,
    #[ts(type = "number")]
    pub input: u64,
    #[ts(type = "number")]
    pub cached_input: u64,
    #[ts(type = "number")]
    pub output: u64,
    #[ts(type = "number")]
    pub reasoning: u64,
}
