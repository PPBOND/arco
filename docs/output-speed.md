# Observed output token rates

Arco uses native token usage, never character counts, guessed chunk sizes or a
substitute tokenizer. An input, cached-input, reasoning or output counter is not
silently substituted for another. Reasoning and tool-argument tokens remain part
of output when the native agent includes them in its output counter.

There are two explicit measurement bases:

- `counterWindow`: the change between two native cumulative output counters,
  divided by the time between their observations in the same message or turn.
  Claude's `message_start` supplies the explicit initial counter; the final
  increasing `message_delta` supplies the endpoint. The whole initial counter
  is subtracted. Duplicate counts and a delayed `message_stop` do not extend
  that window. This is a counter-delivery rate, not an engine decode benchmark
  or a measurement starting at the first visible character.
  Magpie Messages uses the same window inside `arco-magpie` and sends the sample
  through ACP.
  Codex uses the known pre-turn counter and request time when available.
  A fresh thread starts at zero. Without a baseline, such as after resuming,
  the first report starts the window and only later increases count.
  A successful turn without a baseline keeps its last measured window.
- `turnAverage`: the change in native cumulative thread output between a known
  pre-turn baseline and that turn's final usage, divided by the complete observed
  turn time. Codex does not provide an aligned first-chunk token count, so this
  includes waiting, prompt processing and tool execution. A late same-turn usage
  receipt can correct the count while the completion timestamp stays fixed.
  Unknown baselines prevent a whole-turn average. Counter resets and interrupted
  or failed turns clear both measurements.
  When Magpie lacks a counter window, it uses the sum of native output counts
  from every request in the successful turn and the time spent on that turn,
  including tools. A missing request count leaves that average unavailable.

When reopening Codex history, Arco can recover a turn average from a matching
recorded start and completion, cumulative output delta and native duration.
Missing or inconsistent measurements leave the rate unavailable.

Both bases are approximate. Live observations use client monotonic time.
Magpie sends `tokens`, `elapsedMicros` and `basis` under
`usage_update._meta["arco.dev/outputSpeed"]`. Older clients still receive context
usage from `used` and `size`.
Restored averages use the recorded duration in milliseconds. Time and count belong to the same message/turn.
Completed native identities reject replay. Foreign receipts cannot overwrite a
new turn's baseline; if they make its baseline uncertain, its rate is hidden.
Starting new work clears the previous displayed value and emits the change.
Identity sets grow linearly with live-session native events and are released
with the adapter session; they do not materialize historical message bodies.

`OutputSpeed.tokens` is the numerator for this measurement, separate from the
billing/context counters. Optional `basis` and `elapsedMicros` preserve wire
compatibility. Current clients prefer microseconds; legacy clients can use
`ms`. No rate is emitted for non-positive counter changes or an unmeasurable
interval. The previous arbitrary50-token/500-ms filter is removed. Small samples
remain approximate observations; there is no invented smoothing, peak selection
or speed cap. The UI rounds for display only.

For example, native counts17 and117 received two seconds apart give50 tok/s.
Repeating117 later or delaying the stop metadata does not change the result.
A complete turn producing200 native output tokens over ten seconds gives an
average20 tok/s, including its waits and tools.

## Sources checked through Exa

[NVIDIA AIPerf metrics reference](https://docs.nvidia.com/aiperf/reference/ai-perf-metrics-reference)
separates per-request decode, full-response, end-to-end and aggregate throughput.
Its first-chunk correction subtracts all tokens in the initial chunk when known;
assuming one token overcounts a bundled first chunk. It also explains the timing
mismatch caused by suppressed generated content and the limits of client timing.

[NVIDIA GenAI-Perf metrics](https://docs.nvidia.com/deeplearning/triton-inference-server/user-guide/docs/perf_analyzer/genai-perf/README.html#metrics)
separates TTFT, inter-token latency, per-user throughput and benchmark-wide
throughput. The project now directs new benchmarking work to AIPerf.

[Anthropic streaming messages](https://platform.claude.com/docs/en/build-with-claude/streaming)
documents message ordering, cumulative usage, buffered tool arguments and omitted
thinking text. [OpenAI reasoning](https://developers.openai.com/api/docs/guides/reasoning)
explains that reasoning contributes to native output usage even when it is not
visible in the response. These are not tokens that a visible-text clock can
silently account for.

The implementation changes measurement and presentation only. It adds no agent
switches, prompts, model requests, credentials access or live-agent benchmarks.
