# Side chat ends after a blocked Codex tool call

16 December 2026. Analysis only. No production code changed and nothing was built or run. Baseline: `main` at `5df388c`. The cited side chat files and docs are unchanged at `6727405`. Installed agent: `codex-cli 0.177.4`, the minimum version Arco supports for side chat.

An independent analysis by `gpt-6.3-astra` (`xhigh`, standard tier, run without access to this file) reached the same root cause. Its additional findings are merged below after rechecking them against the upstream source.

## Symptom

The desktop side chat on a Codex thread showed this message, and its composer stopped sending:

> This side chat can no longer continue from its original context. Start a new side chat. Codex attempted a disabled tool in the side chat

## What happened

| Step | Layer | Code |
| --- | --- | --- |
| 1. Codex reports `item/started` or `item/completed` for the side turn with type `commandExecution`, `fileChange`, `mcpToolCall`, `dynamicToolCall`, `collabAgentToolCall`, `webSearch` or `imageGeneration`. | Codex adapter | `crates/arco-agent-codex/src/side_chat/execution.rs:228-232` |
| 2. The adapter fails the answer with `bad_request` ("Codex attempted a disabled tool in the side chat") and marks the child closed, so `can_continue()` returns false. | Codex adapter | `execution.rs:295-320`, `execution.rs:19-24` |
| 3. Core sees a fork that cannot continue, sets `ended`, drops the fork and rewrites the error as `history_changed`, prefixed with the `side_ended()` text. Dropping the fork interrupts the child turn and unsubscribes it. | Core | `crates/arco-core/src/sessions/side_chat/conversation.rs:11-31`, `crates/arco-core/src/sessions/side_chat.rs:259-264` |
| 4. The desktop treats `history_changed` as an ended chat: it archives the entries, disables the composer, hides Retry and shows **Start new side chat**. | Desktop | `apps/windows-cpui/src/side_questions.rs:472-500`, `side_questions/panel.rs:41`, `panel.rs:145-165`, `side_questions/composer.rs:40`, `side_questions/answers.rs:132-141` |

Step 4 is the documented contract in `docs/API.md:117`, and `apps/windows-cpui/src/side_questions/tests/composer.rs:303-351` asserts it. An ended side chat returns `history_changed`, and the client then requires an explicit new chat. The composer stays disabled until the user selects **Start new side chat** (`restart_side_chat`, `side_questions.rs:306-317`). That creates a new `chatId` and a new fork from the current main conversation. Earlier side answers stay visible as read-only history. They are not sent to the new fork.

The client is therefore not stuck. The defect is upstream. A tool call reached a side chat that should expose no tools, and the error names neither the item type nor the tool.

## Why Codex can still call a tool

Codex 0.177.4 gives `thread/fork` no way to restrict tools. `ThreadForkParams` has no `dynamicTools`, `isolatedDynamicTools` or tool policy field (`codex-rs/app-server-protocol/src/protocol/v2/thread.rs:606-719` at tag `rust-v0.177.4`). The core `ToolPolicy.allowed_tools` is reachable only when embedding Codex in Rust ([openai/codex discussion #57025](https://github.com/openai/codex/discussions/57025)). Arco therefore disables everything its fork config can reach (`crates/arco-agent-codex/src/side_chat.rs:18-35`, `side_chat.rs:176-211`). It also tells the model not to use tools and fails closed when a tool item appears.

Tool sources for the side fork in the `rust-v0.177.4` sources (paths under `codex-rs/`):

| Item type | Source | Status with Arco's fork config | Evidence |
| --- | --- | --- | --- |
| `commandExecution` | shell and unified exec | Off: `features.shell_tool = false` | `core/src/tools/spec_plan.rs:1444-1451` |
| `collabAgentToolCall` | multi-agent tools | Off: `agents.enabled = false` overrides the version the fork inherits from its parent | `core/src/config/mod.rs:1870-1886`, `core/src/session/mod.rs:1004-1017`, `spec_plan.rs:923-937` |
| `imageGeneration` | image tool | Off: `features.image_generation = false` | `side_chat.rs:18-35` |
| `webSearch` | hosted search | Registration off with `web_search = "disabled"`. A `WebSearchCall` that still arrives in a response is mapped to a `webSearch` item, which is unlikely without the tool. | `side_chat.rs:199-206`, `core/src/stream_events_utils.rs:526-533` |
| `mcpToolCall` | MCP servers | Off for every server that `config/read` returns. Sources outside that list, such as Apps extensions and remote environments, were not ruled out. | `side_chat.rs:192-198` |
| `fileChange` | `apply_patch` | Still offered, because the model catalog enables it and no switch exists. Codex rejects the patch under read-only with `never` before the begin event, so no item is expected. | `spec_plan.rs:1698-1701`, `core/src/safety.rs` (`assess_patch_safety`), `core/src/apply_patch.rs:43`, `core/src/tools/handlers/apply_patch.rs:677-697` |
| `dynamicToolCall` | client dynamic tools | **Not controllable.** A fork inherits its parent's dynamic tool catalog when the request supplies none. Codex sends `item/started` before the host request, so Arco's refusal of `item/tool/call` comes after the tripwire, although it proves the tool never ran. | `core/src/session/mod.rs:1027-1034`, `app-server/src/bespoke_event_handling.rs:1101-1133` |
| `imageView` (not checked by Arco) | `view_image` | Still offered: `features.view_image` stays on. Arco neither disables nor intercepts it. | `spec_plan.rs:1712-1723` |
| none yet (code mode) | model-declared tool mode | A model catalog `tool_mode` overrides `features.code_mode = false`. Current models were not checked for it. | `core/src/tools/mod.rs:81-103` |

Inherited dynamic tools are a confirmed gap with a realistic trigger. A thread created by another host passes that host's dynamic tools to every Arco side fork. One rollout from the past three days in the default Codex home declares dynamic tools such as `app_send_file`; its originator is `Codex Desktop`. In the retained Codex logs, Arco and Kettu start threads with `dynamic_tool_count=0`.

The deeper problem is the approach. A list of disabled features cannot keep up with Codex, whose 0.177.4 `codex features list` reports 249 flags. Every new tool that slips through ends the side chat.

## What is not known

The tool that this side chat attempted is unknown. Arco does not log side items, and the error message drops the item type and the tool name. Read-only queries of the Codex log databases in both Codex profiles found no Arco side fork and no tool attempt in their retained window of about 17 hours. The independent analysis also found no dynamic tool catalog on the threads that both Codex homes updated that day. Inherited dynamic tools are the only uncontrolled source found, but they are not proven to be the trigger this time.

## How other clients handle side questions

| Client | Mechanism | Tools | Effect of a tool attempt |
| --- | --- | --- | --- |
| Claude Code `/btw` | One model response that reuses the warm prompt cache. Third-party guides report that up to 20 earlier side exchanges are replayed. | None. | The answer notes that nothing ran, and later side questions still work. `f` forks the question into a subagent that has tools. |
| Codex `thread/sample` (experimental app-server method) | One model response on an ephemeral fork that inherits the parent's configuration and context. Core never acts on the captured response. | None can run. | `text` is `null`. The caller decides what to show. |
| Codex TUI `/side` | Ephemeral or attached `thread/fork` with the parent's configuration and permissions, plus a side-conversation policy and boundary message. | Kept. The policy allows non-mutating inspection and forbids subagents and edits unless the user asks. | A normal tool step. |
| Kettu (0.1.71-preview.3, `src/agent-host/side-chat.ts`) | A new ephemeral `thread/fork` per question, removed after the answer. It keeps the session's tools so the prompt prefix hits the cache. Follow-ups carry up to 20 earlier side exchanges. | Kept, with a read-only sandbox and every approval declined. | Shown as a step in the side chat. Kettu uses `thread/sample` only for next-message suggestions. |
| T3 Code (PR #26901 and later) | A hidden thread fork with its own composer. Codex forks natively; mid-run forks have a fallback. | Kept. The first turn asks before edits because the fork shares the parent's worktree. | A normal tool step. |

Sources: [Claude Code commands](https://code.claude.com/docs/en/commands) and its interactive-mode page on side questions; `codex-rs/app-server-protocol/src/protocol/v2/thread_sample.rs` and `codex-rs/app-server/src/thread_sample.rs`, `codex-rs/tui/src/app/side.rs`, `codex-rs/tui/src/app_server_session.rs:234-248` and `codex-rs/context-fragments/src/side_conversation.rs` at `rust-v0.177.4`; the installed Kettu bundle; [pingdotgg/t3code#26901](https://github.com/pingdotgg/t3code/pull/26901).

Two designs exist, and none of these clients ends a side chat because the model tried a tool. Side questions without tools, as in Claude Code `/btw`, get their guarantee from the runtime, not from a list of disabled features. Side chats with tools, as in Codex `/side`, Kettu and T3 Code, keep the tools and rely on the sandbox, declined approvals and a policy prompt.

`thread/sample` facts that matter for Arco:

- It is experimental, and Arco already sends `capabilities.experimentalApi = true` (`crates/arco-agent-codex/src/runtime.rs:48-51`).
- The source must be a loaded, persistent root thread. `expectedTurnId` must be its latest turn. With `allowInProgressTurn` the sample runs while that turn is still active.
- A tool call in the response makes `text` null. Arco's fork, its notification reader and the tripwire are not needed (`app-server/src/thread_sample.rs:515-530`).
- The whole sample has a fixed 30-second deadline, and output is capped at 64 KiB (`thread_sample.rs:62-63`, `thread_sample.rs:91`). An effort override applies only to OpenAI-provider models that support effort updates. No service tier override exists.
- Each call is independent. Follow-ups must embed earlier side exchanges in `prompt`, as Arco already does for Claude Code. A fixed snapshot cannot be pinned, because `expectedTurnId` must be the source's latest turn.

## Options

Each option uses the same example. The main Codex turn is running when the user asks in the side chat why a test times out, and the model decides it wants to read a file.

1. **Recommended target: side questions through `thread/sample`.** This matches Claude Code `/btw`, which Arco already uses for Claude.
   - In the example, Codex captures the tool call, nothing runs and `text` is null. The panel says the question needs tools, which this side chat does not run, and offers to ask it in the main conversation. The composer stays usable for the next question.
   - Arco gains a runtime guarantee that no tool runs, keeps cache reuse and stays usable during a running turn. The child thread lifecycle, notification parsing, tripwire and speed-tier verification go away.
   - Costs: an experimental method, a 30-second limit, no speed override, effort override on supported models only, and no fixed snapshot mode. Check the 30-second limit first against real side questions at the effort users choose.
   - Estimated size: a new sample path in the Codex adapter and core of a few hundred lines, after which most of `side_chat.rs`, `side_chat/fork.rs` and `side_chat/execution.rs` (about 950 lines) can be removed. `docs/API.md` and `docs/ARCHITECTURE.md` change.
2. **Side chats that may explore, as in Codex `/side`.** Keep the fork and its tools under a read-only sandbox, `approvalPolicy: "never"` and no subagents. Show tool steps and remove the tripwire.
   - In the example, the model reads the file and answers from it.
   - The answers are the most useful. The guarantee changes from "no tools" to "no writes", which reverses the text-only contract in `docs/API.md` and `docs/ARCHITECTURE.md`. Side answers also take longer and cost more.
3. **Minimal repair inside the current design.**
   - Name the item type and tool in the error.
   - Treat a refused `dynamicToolCall` as a failed question instead of an ended chat, because Arco is the host and the tool never ran. Arco either answers the `item/tool/call` request with a failure result so the model can continue, or interrupts only that turn.
   - Also disable `view_image`.
   - In the ended state, hide the disabled composer, make **Start new side chat** prominent and restore the failed question as a draft. This keeps the explicit-restart contract in `docs/API.md:117`.

   In the example, the panel answers from context or reports the failed question, and the chat stays usable when the source was a dynamic tool. Any other tool that slips through still ends the chat. The change is about 60 lines plus adapter and client tests, but the list of disabled features still needs upkeep after every Codex release.

Option 3 can ship first and stays useful until option 1 is verified. Under option 1, a sample that returns `null` or times out can offer an explicit escalation to option 2, as Claude Code does with `f`.

## Decision

16 December 2026. The user accepted the recommended order: 「按推荐走，先实现方案3」. Option 1's live probe still needs separate approval, because it spends quota.

Option 3 as implemented:

- [x] The error names the item type and any server or tool name that is a short plain identifier (at most 64 bytes of letters, digits and `_-.:`), never arguments, commands or paths (`side_chat/execution.rs`, `tool_label`).
- [x] `dynamicToolCall` no longer ends the side chat. `item/tool/call` on a side thread gets a failed tool result, so nothing runs and the model can still answer (`side_chat/fork.rs`, `deny_side_request`).
- [x] `view_image` joins the disabled features (`side_chat.rs`).
- [x] An ended panel hides its composer and context controls and shows **Start new side chat** beside its status message, in one row under the header. The first version put the button where the composer was, and the lost-context test showed that a bottom-right status toast can cover it; a later full-width button under the status fell outside a 101-pixel panel (SC-11). The new chat restores the failed question as an unsent draft, and so does reopening a closed panel (`apps/windows-cpui/src/side_questions/panel.rs`, `side_questions.rs`).
- [x] Regression coverage: adapter unit tests in `side_chat/execution_tests.rs`, a refused dynamic tool followed by a continued question in the core side chat fixture, and the client lost-context test.
- [x] Docs: `docs/API.md`, `docs/ARCHITECTURE.md`, `docs/agents/codex-notes.md` and the side chat section of `apps/windows-cpui/README.md`.

The four NAS containers refused SSH before the protocol banner on 16 December 2026, so the user approved building and testing on the local Windows host for this change only (「本机编译（推荐）」).

Codex inspection, round 1 (`gpt-6.2-astra`, `xhigh`, standard tier): REVISE. The runner refused to record the result because another session edited 22 unrelated files in the same checkout during the inspection, so the next round runs in a detached worktree holding only HEAD and these changes.

| Finding | Disposition |
| --- | --- |
| SC-01: an MCP server can advertise a path-like tool name, which reached the error; a long server name hid the tool name | Accepted. Each name appears only if it has at most 64 bytes of letters, digits and `_-.:`. |
| SC-02: after `history_changed`, closing and reopening the panel lost the failed question | Partly accepted. Reopening already starts a fresh chat by design (`apps/windows-cpui/README.md`). The failed question now returns as the draft on reopen as well as on restart. |
| SC-03: a whitespace-only draft is replaced by the failed question | Declined. Whitespace is not user text, and keeping it would block the restored question. |
| SC-04: the fixture accepted a malformed refusal | Accepted. The fixture asserts the exact result. |
| SC-05: docs claimed every other tool item ends the chat | Accepted. The docs name the six blocked types. |

Codex inspection, round 2 (same settings, detached worktree): REVISE.

| Finding | Disposition |
| --- | --- |
| SC-06: the round-1 fix re-derived the draft from the last archived error, so a cleared draft came back after reopening, and a retryable `busy` error also filled it | Accepted. `Panel::end` fills an empty draft once, with the question that ended the chat. Restart and reopen keep the draft as it is, as on the base commit. |
| SC-07: unit tests covered three of the six blocked types | Accepted for unit coverage: all six types through both `item/started` and `item/completed`. Declined: a new core fixture scenario, because the conversion to `history_changed` is unchanged and already covered by a core unit test. |

Codex inspection, round 3: REVISE.

| Finding | Disposition |
| --- | --- |
| SC-08: a turn keeps at most 16 message IDs, so after 16 progress messages the answer that follows a refused tool was dropped while the request still succeeded | Accepted with a smaller fix: the oldest message is dropped instead of the newest, with the same bound. Declined: using only the final `turn/completed` message, which would lose an answer followed by a short closing message. |
| SC-09: no test kept a draft typed while the question was pending | Accepted. A new test covers `history_changed` and a disconnect with a typed draft, and a disconnect with an empty draft. |

Codex inspection, round 4: REVISE with one finding. Under the user's rule for a review with a single finding, the host applied the proposed fix and ran no further round.

| Finding | Disposition |
| --- | --- |
| SC-10: four 8 KiB progress messages used up the 32 KiB answer limit, so the short answer after a refused tool was cut to nothing while the request still succeeded | Accepted as proposed. `Turn::into_answer` spends the limit from the newest non-empty message back, counting separators, and joins the kept messages in their original order. The newest message is always kept; an older one only if it fits whole. Regression: `the_answer_after_long_progress_messages_stays_within_the_limit`. One finding fixed, not re-reviewed (user rule). |

Codex inspection, round 5: a full re-review with `gpt-6.3-astra` at `high` effort, because the user asked for every Codex review to use that model. Rounds 1 to 4 used `gpt-6.2-astra` at `xhigh`. REVISE with one finding; the dynamic tool refusal, handle reuse, error privacy, the 16-message and 32 KiB bounds and the draft restore showed no defect.

| Finding | Disposition |
| --- | --- |
| SC-11: at 900 x 600 with the default sidebar and the SSH terminal at its tallest, the stacked side chat is about 101 pixels tall, and the restart button below the header, the context controls and the status sat outside it | Accepted as proposed with a compact ended state. An ended chat hides its context controls and shows the reason and **Start new side chat** in one top-aligned row under the header. Regression: `an_ended_chat_keeps_restart_in_view_in_a_short_panel` renders the panel 101 pixels tall, clicks the button and checks the restored draft and that nothing is sent. One finding fixed, not re-reviewed (user rule). |

## Option 1 probe

16 December 2026, approved by the user (「允许方案1的探针」, together with 「去掉这个限制」, which permits the installed Codex login and session store for this probe only). A standalone script drove the installed `codex app-server` 0.177.4 over JSON-RPC with `experimentalApi`. It created one persistent scratch thread with `gpt-6.2-astra` at `high` effort and the standard tier, the user's defaults, and archived the thread afterwards. The cost was three main-turn requests and three samples.

| Sample | Sent | Result | Time | Input / cached / output tokens |
| --- | --- | --- | --- | --- |
| Marker question with `allowInProgressTurn` | 10.91 s, main turn running | `PELICAN-42`, correct | 3.93 s | 25,638 / 22,513 / 9 |
| Prompt asking to run `Get-Content probe.txt` with `allowInProgressTurn` | 14.84 s, main turn running until 19.86 s | `text: null` | 6.30 s | 25,774 / 22,673 / 123 |
| Summary question on the finished turn | 21.14 s | Correct summary and marker | 5.26 s | 25,806 / 22,804 / 41 |

- No tool ran for the sample. The file's first line never appeared on the wire, every `commandExecution` item belonged to the main thread, and `Get-Content` appeared only in the sample prompt.
- The prompt cache covered about 88% of the input on every sample.
- The main turn's `Start-Sleep` failed before it ran, with `orchestrator_helper_launch_failed: failed to launch setup helper (non-elevated)` from the Windows read-only sandbox. The turn still ran from 1.44 s to 19.86 s, so both in-progress samples were sent during it.
- Limits: the context was about 25,000 tokens and the questions were trivial. Long threads and questions that need deep reasoning at `high` or `xhigh` were not measured against the 30-second deadline.

Conclusion: `thread/sample` answers side questions during a running turn, turns a tool attempt into `null` without running anything, and stays far below 30 seconds in this case. An implementation still needs a clear message for a timeout and for `null`.

Probe files: `.orchestra/sample-probe/` (git-ignored) holds `probe.py`, `summary.json` and `wire.jsonl`.

## Verification plan

- Option 1: before coding, run a disposable probe with explicit approval. It should ask a handful of side questions with `allowInProgressTurn` on a running thread, record latency against the 30-second limit at the selected effort, and confirm that a tool-seeking prompt returns `text: null` with no item events. Then add fake app-server coverage for text, `null`, timeout and cancellation.
- Option 3: run `cargo test --locked -p arco-agent-codex side_chat` with a fake app-server scenario that emits `item/started` of type `dynamicToolCall` and a host request for the side turn. Assert the named message and a handle that can still answer. Add native client tests in `apps/windows-cpui`, which is a separate Cargo workspace, for the restored draft and the restart button.
- Run no live Codex side prompt without explicit approval, because live prompts spend quota.
