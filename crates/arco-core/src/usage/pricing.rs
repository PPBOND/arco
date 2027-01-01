//! Standard text API prices. Resolve tiers while individual requests are still available.
use arco_proto::rpc::{UsageEstimate, UsageTokens};
use serde::{Deserialize, Serialize};

// Price or accounting changes re-read available records. Older binaries also invalidate these
// estimates when they write a file stamp in their own format.
pub(super) const STAMP: &str = "price1:";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct CacheWrites {
    pub short: u64,
    pub long: u64,
}

#[derive(Clone, Copy)]
struct Rates {
    // USD nanos per token, equivalently USD per million tokens multiplied by 1,000.
    input: u64,
    cached: u64,
    output: u64,
    write: u64,
    long_write: u64,
}

impl Rates {
    fn standard(input: u64, cached: u64, output: u64) -> Self {
        Self {
            input,
            cached,
            output,
            write: input,
            long_write: input,
        }
    }

    fn with_writes(mut self, short: u64, long: u64) -> Self {
        self.write = short;
        self.long_write = long;
        self
    }
}

fn model_id(name: &str) -> &str {
    let name = name.rsplit('/').next().unwrap_or(name).trim();
    let name = name.strip_suffix("[1m]").unwrap_or(name);
    if let Some(base) = name.strip_suffix("-latest") {
        return base;
    }
    if let Some((base, date)) = name.rsplit_once('-')
        && date.len() == 8
        && date.bytes().all(|ch| ch.is_ascii_digit())
    {
        return base;
    }
    let end = name.len().saturating_sub(11);
    if let Some(date) = name.get(end..)
        && date.len() == 11
        && date.bytes().enumerate().all(|(i, ch)| {
            if matches!(i, 0 | 5 | 8) {
                ch == b'-'
            } else {
                ch.is_ascii_digit()
            }
        })
    {
        return &name[..end];
    }
    name
}

fn rates(model: &str, request_input: Option<u64>) -> Option<Rates> {
    // https://developers.openai.com/api/docs/pricing#text-tokens
    let tiered = match model {
        "gpt-6.3-astra" | "gpt-6.2-astra" => Some((8000, 400, 40000, true)),
        "gpt-6-astra" => Some((10000, 1000, 50000, true)),
        "gpt-6.2-sol" | "gpt-6.1-sol" => Some((2000, 100, 10000, true)),
        "gpt-6-sol" => Some((2000, 200, 10000, true)),
        "gpt-6.1-terra" => Some((1000, 50, 5000, true)),
        "gpt-6-luna" => Some((100, 10, 500, true)),
        "gpt-5.6-sol" => Some((5000, 500, 30000, true)),
        "gpt-5.6-terra" => Some((2000, 200, 12000, true)),
        "gpt-5.6-luna" => Some((200, 20, 1200, true)),
        "gpt-5.5" => Some((5000, 500, 30000, false)),
        "gpt-5.5-pro" | "gpt-5.4-pro" => Some((30000, 30000, 180000, false)),
        "gpt-5.4" => Some((2500, 250, 15000, false)),
        _ => None,
    };
    if let Some((mut input, mut cached, mut output, writes)) = tiered {
        if request_input? > 272_000 {
            input *= 2;
            cached *= 2;
            output = output * 3 / 2;
        }
        let rates = Rates::standard(input, cached, output);
        return Some(if writes {
            rates.with_writes(input * 5 / 4, input * 5 / 2)
        } else {
            rates
        });
    }
    // The individual Codex model pages list the same standard rates as their base models.
    match model {
        "gpt-5.4-mini" => return Some(Rates::standard(750, 75, 4500)),
        "gpt-5.4-nano" => return Some(Rates::standard(200, 20, 1250)),
        "gpt-5.3-codex" | "gpt-5.2-codex" | "gpt-5.2" => {
            return Some(Rates::standard(1750, 175, 14000));
        }
        "gpt-5.2-pro" => return Some(Rates::standard(21000, 21000, 168000)),
        "gpt-5.1" | "gpt-5.1-codex" | "gpt-5.1-codex-max" => {
            return Some(Rates::standard(1250, 125, 10000));
        }
        "gpt-5.1-codex-mini" => return Some(Rates::standard(250, 25, 2000)),
        "gpt-4.1" => return Some(Rates::standard(2000, 500, 8000)),
        "gpt-4.1-mini" => return Some(Rates::standard(400, 100, 1600)),
        "gpt-4o" => return Some(Rates::standard(2500, 1250, 10000)),
        "gpt-4o-mini" => return Some(Rates::standard(150, 75, 600)),
        _ => {}
    }

    // https://platform.claude.com/docs/en/about-claude/pricing#model-pricing
    let (input, cached, output) = match model {
        "claude-fable-5-2" | "claude-mythos-5-2" => (8000, 200, 40000),
        "claude-fable-5-1" | "claude-mythos-5-1" => (10000, 250, 50000),
        "claude-fable-5" | "claude-mythos-5" => (10000, 1000, 50000),
        "claude-opus-5-6" | "claude-opus-5-5" => (4000, 200, 20000),
        "claude-opus-5" | "claude-opus-4-8" | "claude-opus-4-7" | "claude-opus-4-6"
        | "claude-opus-4-5" => (5000, 500, 25000),
        "claude-opus-4" | "claude-opus-4-1" => (15000, 1500, 75000),
        "claude-sonnet-5-6" | "claude-sonnet-5-5" => (2000, 100, 10000),
        "claude-sonnet-5" => (2000, 200, 10000),
        "claude-sonnet-4-6" | "claude-sonnet-4-5" | "claude-sonnet-4" => (3000, 300, 15000),
        "claude-haiku-5-5" if request_input? > 100_000 => (500, 50, 2500),
        "claude-haiku-5-5" => (100, 10, 500),
        "claude-haiku-4-5" => (1000, 100, 5000),
        _ => return None,
    };
    Some(Rates::standard(input, cached, output).with_writes(input * 5 / 4, input * 2))
}

pub(super) fn estimate(
    model: &str,
    tokens: &UsageTokens,
    writes: CacheWrites,
    request_input: Option<u64>,
) -> UsageEstimate {
    let n = tokens.input.saturating_add(tokens.output);
    if n == 0 {
        return UsageEstimate::default();
    }
    let Some(rates) = rates(model_id(model), request_input) else {
        return UsageEstimate::default();
    };
    let cached = tokens.cached_input.min(tokens.input);
    let rest = tokens.input - cached;
    let long = writes.long.min(rest);
    let short = writes.short.min(rest - long);
    let usd_nanos = [
        (rest - long - short, rates.input),
        (cached, rates.cached),
        (short, rates.write),
        (long, rates.long_write),
        (tokens.output, rates.output),
    ]
    .into_iter()
    .map(|(tokens, price)| u128::from(tokens) * u128::from(price))
    .sum::<u128>()
    .min(i64::MAX as u128) as u64;
    UsageEstimate {
        tokens: n,
        usd_nanos,
    }
}

#[test]
fn prices_use_the_request_tier_and_do_not_count_reasoning_twice() {
    let used = UsageTokens {
        input: 272_000,
        cached_input: 270_000,
        output: 1000,
        reasoning: 800,
        ..Default::default()
    };
    let price = |input| {
        estimate(
            "openai/gpt-6.3-astra-2026-12-03",
            &used,
            CacheWrites::default(),
            input,
        )
    };
    assert_eq!(price(Some(272_000)).usd_nanos, 164_000_000);
    assert_eq!(price(Some(272_001)).usd_nanos, 308_000_000);
    assert_eq!(price(None), UsageEstimate::default());
}

#[test]
fn claude_cache_writes_and_hits_use_their_own_rates() {
    let used = UsageTokens {
        input: 1000,
        cached_input: 500,
        output: 100,
        ..Default::default()
    };
    let writes = CacheWrites {
        short: 200,
        long: 100,
    };
    let result = estimate("claude/claude-opus-5-6", &used, writes, Some(used.input));
    assert_eq!(
        result,
        UsageEstimate {
            tokens: 1100,
            usd_nanos: 4_700_000
        }
    );
    assert_eq!(
        estimate("custom-model", &used, writes, Some(used.input)),
        UsageEstimate::default()
    );
}
