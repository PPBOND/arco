# C6 code review: Arco 1.1.0 conversation takeover (complete integration, regressions, residual risk)

**Verdict: CHANGES REQUIRED.** There are no blocking findings, 3 major findings (C6-01 to C6-03) and 9 minor ones (C6-04 to C6-12).

The three majors:
- **C6-01:** the handoff text is sent out of chronological order and with no position markers, so the destination can follow a superseded instruction.
- **C6-02:** the handoff is not fitted to the destination's capacity. A fresh destination gets no check at all, and a resumed one is filled to within about 1,024 tokens of its window.
- **C6-03:** model budgets are labelled "Across conversations" but only count enrolled conversations, and new conversations are never enrolled automatically.

Most C5 fixes hold: C5-01, 02, 04 and 10 are resolved, C5-05 is resolved for resident and Codex-paged sources, and C5-03 and C5-06 to C5-09 are mostly resolved.

The review was read-only. I edited, built and ran nothing, started no agents and used no network or remote machine. Commands were limited to git status/diff/show/rev-parse, `git diff --check`, sha256sum, grep, sed, awk, ls, cat and wc. I also read the implementer's `.orchestra/c5` logs and two exported frames. Line numbers refer to this worktree; "conversation.rs" without a crate means the Core file.

## 1. Identity evidence, hashes and worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

- **Concrete model is Claude Opus 5.5: confirmed** as stated and as sent. At the final check, this session's local transcript had 108 api-request entries, and all 108 carry `"model":"claude-opus-5-5"`. The model actually served cannot be observed from here.
- **Effort is max: confirmed as requested and sent.** `CLAUDE_EFFORT=max`, and all 108 api-request entries carry effort `max`. Responses do not echo effort, so the effort the server applied cannot be observed.

All values were identical at the start and the end of the review:

| Item | Value |
|---|---|
| HEAD | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| `git diff --binary \| sha256sum` | `6a6a5b1d867eb4f9050ea68c437497ec94ea32e6afe96ad5b80ff70953a45a76` (42 files, +6327/−505). `.orchestra/c5/frozen.patch` has the same hash. |
| Core `conversation.rs` | `01b400acab2cd035a2e7a2ed99663fe497bb9b5ec61800b543d3459f5e36cb4a` (5994 lines) |
| Proto `conversation.rs` | `15cc50b5f73543dfe2155c8e21f5c780c48ce2f2012ead69eafa16accf0ef3c9` (287 lines) |
| Design `docs/conversation-takeover.md` | `199c0ebb3ec8aa7198f829cc146da2017a5ed95d17b3def1467d1e5f9928c937` |

**`git status --short`, identical at start and end:**
- 42 modified tracked files, the brief's list from `Cargo.lock` to `docs/agents/claude-notes.md`.
- 4 untracked entries: `crates/arco-core/src/conversation.rs`, `crates/arco-proto/src/conversation.rs`, `docs/conversation-takeover.md` and `docs/evidence/conversation-takeover/`.
- `git diff --check` is clean.

## 2. Verdict

**CHANGES REQUIRED**

- **Blocking:** none.
- **Major, new:**
  - C6-01: the handoff is rendered out of chronological order with no position markers.
  - C6-02: no capacity adaptation for fresh destinations, and no working reserve for resumed ones.
  - C6-03: model budgets are labelled "Across conversations", but new conversations are never enrolled.
- **Minor, new:** C6-04 to C6-12.
- **Declared deviations still open:**
  - C1-11: no candidate isolation (documented).
  - C1-02: the contract is a subset of the design.
  - C1-08: provenance is limited to tails of earlier members.

## 3. Recheck

### C5 findings

| ID | Status | Evidence | Still missing, or new defect |
|---|---|---|---|
| C5-01 | Resolved | Source sample is `handoff_sample(192×(1+pages))` (`conversation.rs:1594-1600`). A cold non-paged destination is metadata only (`sessions.rs:519-626`); only Codex pages (`:572-624`). A fresh destination's permissions come from `cached_catalogue`, with no probe (`conversation.rs:1752-1772`, `service.rs:1368-1388`). Earlier members are at most 4 × 32 items, and gaps are disclosed (`conversation.rs:1793-1810`). A one-entry 90 s cache is keyed on bounded inputs (`:1825-1897`). `preview_owner` refuses a cold non-paged source (`sessions.rs:508-517`). | Submit still materializes an existing cold destination through `Core::thread` (`conversation.rs:2231-2234`, `:2280-2282`). This happens after consent and is declared, so it is acceptable. The cache is taken on submit (`:1837`), so a failed submit recomputes. Unmeasured. |
| C5-02 | Resolved | `/` and `@` read `conversations.cachedCommands`, which is cache only (`completions.rs:297-313`, `service.rs:1390-1413`). An explicit "Load commands · May start the agent" action handles a miss (`completions.rs:649-668`, `:709-736`). Draft warming skips `/`, `@` and pending switches (`chat.rs:2856-2864`). | Choosing an uncached agent in the model menu still calls `agents.options` with `prepare:true`. The user requested this, and the row is labelled "May start agent on first open". |
| C5-03 | Mostly resolved; residual is C6-04 | Deferred ledger handle plus a background open thread (`service.rs:173`, `:208`; `conversation.rs:56-70`, `:1394-1418`). Phase, cost and closable indexes (`:475`, `:551-562`). New stores use incremental vacuum (`:129-131`, `:172`). | `quick_check(1)` is still O(size) (`:132-137`). Every send, `setOption` and side question on every thread waits for it. Nothing is compacted (declared). |
| C5-04 | Resolved | The first sample in each process is a baseline (`claude/session.rs:1215-1257`, `first` at `:1221`). The fallback is `partialMainLoop` (`conversation.rs:3115-3129`). | The first managed turn in each process is partial (declared and labelled). |
| C5-05 | Resolved for resident and Codex-paged sources | A 4 KiB tail of failed output is kept (`sessions.rs:111-152`, `:201-209`). Codex re-reads at most 4 failed rows, checking ordinal and ID (`:596-620`). Excerpts are 1.5 KiB (`conversation.rs:842-857`). Truncation is disclosed (`:1228-1230`). | Lines over 1.5 KiB with no newline are omitted (declared). See C6-08. |
| C5-06 | Mostly resolved | A fair one-permit slot is taken before the ordering guard is dropped (`:1541-1587`). Settlement receives the `operations` guard (`:3711-3725`). `TurnBreakdown` is spawned off the event loop, and confirmation waits for it (`sessions.rs:1437-1503`). | `operations` is still held through `admit_native` and while queued for the slot, so `interrupt` (`sessions.rs:2316`) waits. Minor. |
| C5-07 | Mostly resolved | Usage is read in a deferred read transaction, and warnings are latched only on an actual warning (`:4174-4186`). Trigger counters (`:475-502`). Bounded turns and segments (`:4364-4401`). Indexed prefixes, anchors and proofs (`:744-760`, `:554-557`, `:1643-1654`). | `invalidate_coverage` filters `source=? OR target=?` with no index on `source` (`:4086-4096`). The reset sum in `set_policy` (`:4287-4294`). Both are rare paths. |
| C5-08 | Mostly resolved | `(?-u:\b)` (`:803-810`). Extraction, stripping and digests run in `spawn_blocking` (`:1684-1689`, `:1825-1890`, `:2063-2101`, `:2183-2224`). `state.json` writes are off the async workers (`:1523-1529`). | — |
| C5-09 | Mostly resolved | Bodies over 32 KiB are staged by SHA-256 with 64/256 MiB caps (`:214-303`). Retire triggers and reaping (`:503-517`, `:330-374`). | The file write and fsync happen inside the open IMMEDIATE transaction on the single writer (`:271-301`, called at `:1995`, `:2406`, `:3485`). The design asks for this before the transaction. Declared. |
| C5-10 | Resolved (unmeasured) | Collapsed, paged handoff in the timeline (`lib.rs:2149-2171`, `document.rs:716-724`). 4 excerpts per page (`completions.rs:1199-1202`). Paged usage (`:1348-1400`). | No frame timings against 1.0. |

### Earlier findings still open after C5

| ID | Now | Evidence and what is still missing |
|---|---|---|
| C4-01 | Resolved | `close_estimate` with compare-and-set (`conversation.rs:4190-4207`). UI at `completions.rs:2071-2081`. RPC requires `confirmed` (`rpc.rs:414`). |
| C4-02 | Resolved | Fixed through C5-04. |
| C4-08 | Mostly (unchanged) | Preview still observes the 192-item source sample (`:1623-1628`). Turn ends on a member from before enrollment become gaps (`:3143-3150`). |
| C4-10 | Mostly (declared) | `guard_model_id` (`:643-663`). |
| C3-06 | Mostly resolved | The ordinal is ignored for stable evidence (`:828-840`, `:1172-1176`, `:1267-1280`). Untimestamped partial samples keep the ordinal (declared). |
| C2-02 | Mostly resolved | Preview cache. Submit re-samples by design. |
| C2-03 | Resolved | Close action. |
| C2-04 | Mostly resolved | Native turn binding and aliases (`:2932-2941`, `:4024-4035`; `codex/session.rs:325-329`; `acp/session.rs:283`). Positional fallback remains (declared). |
| C2-06 | Mostly resolved | `prepareResend` restores a draft after a duplicate-risk confirmation, on the same member only (`rpc.rs:526`, `conversation.rs:3809-3891`). It never resends. |
| C2-14 | Mostly (declared) | `conversation.rs:2158-2163`. |
| C2-17 | Mostly resolved | Bounded to 512. |
| C1-02 | Partly (declared) | `API.md`, section "1.1 desktop conversation methods". |
| C1-03 | Mostly | No reset journal (`:1444-1506`). No backup before migration (`:164-168`); acceptable because no 1.0 ledger exists to migrate. See C6-04. |
| C1-04(c) | Resolved for the three instrumented adapters | `submit_once` maps errors by whether the prompt write started (`service.rs:1281-1313`). |
| C1-05 | Mostly (unchanged) | In-memory wait polling every 200 ms for up to 23 h (`conversation.rs:2007-2035`). |
| C1-06 | Mostly resolved | — |
| C1-08 | Partly (declared) | Only resident or Codex earlier members, at most 4 × 32 items. |
| C1-09 | Mostly, with new defect C6-01 | Early goals are seeded (`sessions.rs:239-268`, `:577-594`). The order is lost. |
| C1-10 | Mostly | Explicit permission approval on every cross-tool switch (`conversation.rs:2179-2181`). Access is checked before the write (`claude/lib.rs:457-460`, `codex/lib.rs:384-387`, `acp/lib.rs:879-882`). Narrower source settings are not carried (`conversation.rs:2476-2479`). |
| C1-11 | Not resolved (documented) | `SECURITY.md`. |
| C1-12 | Mostly (unchanged) | Only soft-deleted members are replaced (`:586-593`). A non-resumable member blocks its agent, because `ensure_idle` requires `resumable` (`:2889-2899`). The exit is to delete that member. |
| C1-13 | Resolved, but see C6-03 | — |
| C1-14 | Mostly (unchanged) | `sessions.rs:2131`. |
| C1-15 | Mostly | See §9. |

### Judgement of the declared remaining limits (C5 response and C5 amendment)

Acceptable as declared:
- page cost;
- activation after approval;
- manual command discovery on a cache miss;
- partial first-turn auxiliary usage;
- omission of unbroken lines;
- a mailbox thread as a follow-up;
- growth of model totals;
- unencrypted staged bodies (disclosed in `SECURITY.md`);
- orphan bodies until next startup;
- positional fallbacks for C2-04 and C3-06;
- C1-08 and C1-02 as declared subsets;
- the comparison feature out of scope.

Understated or not acceptable:
- **"The integrity check can still delay the first mutation."** It delays the first send, `setOption` and side question on every thread, unbound ones included (C6-04).
- **"No same-core 1.0 comparison."** Acceptable for a review round, not for a release. It must be measured.
- **C1-11 (paired devices see provisional destinations and can answer their approvals).** Acceptable only as an explicit release-note limitation.
- **The C5 amendment's "recorded destination headroom":** it is accurate, but it silently replaces D4 line 172 ("Avoid automatic transfer under uncertainty") and D4's definition of available context (reserve for the reply and protocol margin) without saying so (C6-02).

## 4. New findings

### C6-01 · Major · The handoff is rendered in priority order (newest user message first) with no chronology or position markers

**Where:**
- `conversation.rs:1281`: the extraction sort puts users first, newest first.
- `:994-1101`: `select_history` outputs `recent` (the 3 newest users, newest first), then `goals` (oldest first), then `evidence` by category, then `rest` (newest first).
- `:1325-1330`: each row is only `[source, kind, text]`.
- `:1906-1914`: the envelope joins the rows in that order.
- `completions.rs:1199-1205`: the CPUI shows and rebuilds the same order.

**Trigger:** any cross-tool handoff with two or more user messages.

**Example:**
- History: U1 "Use PostgreSQL" → U2 "Actually switch to SQLite" → U3 "Add tests".
- Rendered order: U3, U2, U1, then failure evidence, then the last assistant message.
- A reader taking the list top-down sees "Use PostgreSQL" as the latest instruction.

**Evidence:**
- **Fact:** the order follows from the code above, and nothing re-sorts it.
- **Fact:** the tests only assert that items are present (`:4885-4896`, `:5283-5305`), never their order.
- **Inference:** destination models usually read quoted history top-down as chronological.

**Consequence:** this breaks handoff accuracy ("confirmed constraints and decisions … necessary recent verbatim text"). The destination can act on a superseded instruction.

**Fix:** keep the selection priority, but render the selected sections chronologically (by source, then ordinal), or prefix each row with a position such as "turn 12/40 · latest". Add a header line stating the order. Add a test that asserts order on a U1/U2/U3 correction case.

**Verification gap:** unit test on the order, plus one cheap live check that the destination follows the latest correction.

### C6-02 · Major · The handoff ignores a fresh destination's capacity, and fills a resumed destination to within about 1,024 tokens of its window

**Where:**
- `conversation.rs:1698-1701`: `available` = automatic ceiling (32k or 196k).
- `:1711-1751`: the window is applied only when an existing destination reports both `context_window` and `context_used`, as `window − used − (U+1024)`. There is no reserve for the reply or for CLI overhead.
- `:1752-1772`: for a fresh destination only cached permissions are read.
- `:1775-1777`: unknown context only adds an omission note.
- `:1783-1791`: budgets are the only other cap.
- `:953-982`: the complex ceiling applies with 8 or more tool, plan or notice items, 12 or more user messages, or `has_more`, which is common.

**Trigger:**
- (a) Switching to a new agent with a large extractable history, for example pasted logs. Up to 1 MiB of candidates per source can be extracted (`:1141-1158`), so a 196k-token envelope is reachable (`:4904-4921`).
- (b) Returning to a member that is already well into its window.

**Evidence:**
- **Fact:** there is no per-model window and no reply or working reserve.
- **Inference:** the estimate of 1 token per 3 ASCII bytes over-counts English somewhat. But Claude Code or Codex system prompts, tool schemas, `CLAUDE.md` and MCP tools add tens of thousands of tokens. A 200k-window destination can therefore overflow or auto-compact on its first request.

**Consequence:**
- The requirement "adapt to destination remaining capacity" is unmet in the most common case, the first switch to another tool.
- The provider may reject the prompt, or compact the handoff right away. In both cases the user pays for the tokens.
- No route rollback occurs for Claude: there is no rejection reply, and the route has already switched.

**Fix:**
- Fresh destination: cap at the short ceiling, or at a fraction (for example 50%) of a known window, unless the user explicitly requests more.
- Resumed destination: subtract a working reserve, for example max(16k, 25% of the window).
- Show the estimate and the headroom in the consent dialog.

**Verification gap:** live cheap check per adapter with a synthetic 150k-estimate handoff to a 200k-window model. Record the actual input tokens, any rejection or compaction, and the route outcome.

### C6-03 · Major · Model budgets are labelled "Across conversations", but new conversations are never enrolled, so the limit does not apply to them

**Where:**
- `completions.rs:1862`, `:1979`: the UI labels.
- Enrollment happens only through takeover or `setBudget` (`conversation.rs:2355-2359`, `:2516-2520`, `:4264-4268`).
- `start_with_delivery(..., false)` for normal starts (`sessions.rs:824`).
- `admit_native` returns early for non-members (`conversation.rs:3349-3351`).
- No enrollment code exists: a grep for "enrol" in Core and CPUI finds nothing.

**Trigger:** set an Opus limit, then start new Opus conversations from the composer.

**Evidence:** fact. This contradicts D4 line 191, which says to label policies "Managed conversations only" and to automatically enroll new CPUI starts when a model policy is enabled, and acceptance case V7 ("automatic CPUI enrollment"). `API.md` correctly says "managed"; the UI does not.

**Consequence:** the per-model budget and the "spent" figure understate real use. The pause never triggers in the most common flow, which defeats budget control for part 3 of the requirements.

**Fix:** enroll new CPUI starts transactionally when any model policy is enabled, and note this in the picker. Relabel the panel "Managed conversations only" and show the managed versus visible fraction.

**Verification gap:** test that a new start under an active model limit is admitted against that limit and paused at the threshold.

### C6-04 · Minor · Every send, `setOption` and side question on every thread waits for the background ledger open, including its O(size) integrity check; nothing is compacted

**Where:**
- `sessions.rs:1854`: `send_inner` awaits the ledger unconditionally, holding `operations`.
- `:2369`, `:2649`.
- `conversation.rs:56-70`: the store is not ready whenever the file or backup state exists.
- `:132-137`, `:169-172`: the open path.

**Trigger:** first actions after launch, once any preview or Usage open has created the ledger.

**Consequence:**
- A 1.0-style unbound send now waits for work that grows with ledger size.
- Stop waits too.
- `API.md`'s "skips the ledger" is true only after readiness.

**Fix:**
- Check membership against the `state.json` backup before readiness, and wait only for managed IDs.
- Run `quick_check` only after an unclean-shutdown marker.
- Add compaction later.

**Verification gap:** time to first send with 0, 10k and 100k operations, against 1.0.

### C6-05 · Minor · The consent dialog shows no handoff size, headroom or budget warning, and a warning crossed by a takeover is not surfaced

**Where:**
- `conversation.rs:1955-1958`: `preview.warning` is computed.
- `completions.rs:1171-1238`: the dialog uses neither `tokens`, `available` nor `warning`; the frames confirm this.
- `sessions.rs:1909-1916`: the warning notice is emitted only for plain sends.

**Consequence:** the user approves up to about 196k tokens without seeing the size. A configured warning appears only on the next plain send or when Usage is opened.

**Fix:** a read-only size line, the headroom, and the warning in the dialog. This is not a control, so it fits the user's decision. Latch and emit the warning after a takeover is dispatched.

### C6-06 · Minor · Managed refusals use the generic busy text and offer no path to the fix

**Where:**
- The generic `busy()` (`conversation.rs:30-35`) is used for an inactive source (`:1691-1693`) and for an unknown or dispatching attempt (`:3410-3420`).
- "Inactive conversation member" (`:3404-3409`).
- The CPUI only sets the status line (`application.rs:2581`). The exits exist only in Usage (`completions.rs:1606-1709`).

**Trigger:**
- After A→B, the user opens A from the sidebar and sends, or picks a model there.
- After any unknown delivery.

**Consequence:** the old row looks usable but refuses input. Unknown-delivery holds block every managed send until the user discovers the Usage panel.

**Fix:**
- Mark inactive members and offer "Go to active member".
- Map refusals to specific text ("Delivery unknown · open Usage to resolve").

### C6-07 · Minor · Long sections that were shortened are re-sent on later switches to the same destination

**Where:**
- `:1076-1091`: the shortening length depends on the quota at the section's position.
- `:1865-1875`, `:1301-1323`: the delivered anchor covers the shortened text.
- `:1283-1288`: the next extraction checks the full text.

**Trigger:** a recent or goal user message larger than the quota, sent on A→B, then again on A→B after B→A.

**Consequence:** repeated injection, contrary to the requirement.

**Fix:** record an anchor for the full source section when any representation of it was delivered, or shorten deterministically.

### C6-08 · Minor · A failure tail can expose the body of a multi-line secret, and the code comment claims the opposite

**Where:**
- `conversation.rs:842-857`: the comment "Redact before taking the tail" is false; the code takes the tail first.
- `sessions.rs:201-209`: a 4 KiB tail is taken without redaction.
- `:806-813`: the PEM pattern requires `BEGIN`.

**Trigger:** failed command output that prints a private key whose `BEGIN` line falls outside the last 1.5 KiB.

**Consequence:** key lines appear in the preview. They are reviewable, but privacy filtering is weaker than stated.

**Fix:** redact the whole bounded output before cutting, or drop tails that contain `-----END … KEY-----` without a `BEGIN`. Fix the comment.

### C6-09 · Minor · A failed overlay write now fails a fork after the native fork exists, without detaching it

**Where:** `sessions.rs:978-987` uses `change_state(...)?`. In 1.0, `remember_created_here` logged the error and continued. The function's other error path detaches first (`:966-968`).

**Consequence:** a 1.0 error-path regression: a disk-full or permission error turns a successful fork into an error and may leave a running session.

**Fix:** log and continue, as in 1.0, or detach before returning.

### C6-10 · Minor · A new switch while an interrupted reservation remains fails with an internal UNIQUE error instead of the intended busy message

**Where:** `conversation.rs:1995` inserts a `staged` row with owner `r:{id}`. The owner is the primary key and still exists for a recovery reservation. So `:1996-2003` ("Recover the earlier reservation first") is never reached.

**Fix:** check for an existing reservation before staging, or map the conflict to the busy message.

### C6-11 · Minor · A ledger write failure after a successful native takeover returns success but leaves inconsistent state until restart

**Where:** `conversation.rs:2503-2602`, `:2604`, `:2635-2638`.

**Consequence:**
- The destination is neither a member nor metered.
- The operation stays `dispatching`, so `one_dispatch` blocks managed sends on the source until a restart turns it into unknown.
- The CPUI opens the destination as if everything succeeded.

**Fix:** retry the idempotent record. Failing that, add the in-memory member and the `state.json` backup, and report a reconcile state to the CPUI.

### C6-12 · Minor (verification) · CI-equivalent checks were not run on this tree, and some new Core statements look unformatted

**Where:**
- `.github/workflows/ci.yml` and `CONTRIBUTING.md:40-43` require:
  - `cargo fmt --all -- --check`;
  - `cargo clippy --locked --workspace --all-targets --all-features -D warnings`;
  - workspace tests;
  - the CPUI `fmt --check`.
- The implementer ran clippy `--lib` on six packages and saw one warning.
- Examples that look unformatted: `conversation.rs:257` `let (total,local):(usize,usize)=`, `:2532`, `:4197`.

**Inference:** rustfmt may leave some of these unchanged because of overflowing literals. I could not run it.

**Fix:** run the CI set before release.

### Areas examined with no findings

- **Contracts:**
  - `PROTOCOL_VERSION` is unchanged.
  - Proto only adds a module with no TS export.
  - `TurnBreakdown` is internal.
  - All 20 `conversations.*` arms are behind `client.desktop()`.
  - Legacy `cancelQueued`/`editQueued` keep 1.0 behavior on unbound threads.
- **State files:** `state.json` is backward and forward compatible: container-level `serde(default)`, and the new fields are dropped on a 1.0 rewrite and restored from the ledger.
- **Foreign stores** stay read-only.
- **Locking:** no lock cycles. Every route-gate acquisition is `try_*`, and ledger closures never take thread locks.
- **Exactly-once and receipts:**
  - Receipts dedupe.
  - `recoverOnly` never sends.
  - `one_dispatch` prevents a second send while an attempt is unknown.
  - `submit_once` has no auth retry.
  - ACP retry is disabled for managed prompts.
- **Metering:**
  - Codex cumulative differences.
  - The Claude baseline.
  - The provider split keeps route and model exposure consistent.
  - Side questions use K=1.
  - The close action is compare-and-set.
- **Permissions:** an explicit approval for every cross-tool switch, plus a check against the reviewed values immediately before the write.
- **Memory:** bounded throughout:
  - a single preview cache entry;
  - a mention cache of at most 16 × 512;
  - projections of 1 MiB for the source and 128 KiB per earlier member;
  - extraction capped at 1024 candidates and 1 MiB.
- **Hot paths:** no quadratic paths, and no I/O or RPC waits on the CPUI UI thread.

**Toolchain and lockfiles:**
- `rust-version` 1.91 fits the documented "stable" toolchain (`rust-toolchain.toml`, CI `@stable`).
- The gix-parallel 0.50.2→0.50.1 and gix-packetline 0.24.2→0.24.1 downgrades are needed only to make the 1.91 floor true: 0.50.2, 0.24.2 and parking_lot 0.13 declare Rust 1.95 in the local registry.
- They are unnecessary in the CPUI lockfile, which already requires 1.99.
- The cssparser-macros switch to syn 2 is unrelated to the minimum: it accepts `>=2,<4`, and syn 3.0.10 declares Rust 1.71.
- `regex` 1.13.2 has the same checksum in both lockfiles.

## 5. End-to-end flows

| Flow | Layers traced | Result | Notes |
|---|---|---|---|
| `@model` in a new conversation | `completions.rs:742-763` → `:1132-1152` (sets the composer model) → `application.rs:2885-2905` → `threads.start` | Works | Not enrolled, so not metered (C6-03). |
| `@model` in an existing conversation | `completions.rs:751-763` → `application.rs:2906-2932` → `rpc.rs:571` → `conversation.rs:2053` → `:1589` | Works | Chip outside the body; the span can be undone. |
| Model menu switch | `chat.rs` switch menu → `agents.options` with `prepare:true` (labelled) → route chip | Works | May start the agent; disclosed. |
| Preview and consent dialog | `completions.rs:1154-1261`; Core checks `conversation.rs:2173-2229` | Partly | C6-01, C6-05. |
| Submit | `application.rs:2908-2923` → `rpc.rs:581` → `conversation.rs:2076-2639` → `service.rs:1281` → adapters | Works | C6-02 for size. |
| Queued reservation during a running turn | `conversation.rs:1965-2051` (route gate held, body staged); CPUI polls status (`completions.rs:1082-1120`) | Works | In memory, with polling. |
| Stop, cancel, resume | `sessions.rs:2316` (paused 1→2), `:2253`, `:2217`; UI at `completions.rs:1104-1118`, `:1567-1592` | Works | — |
| Late rejection and recovery | `acp/session.rs:114-122`, `:289-306` → `conversation.rs:3504-3556`, `:2708-2772` (route hold) → `sessions.rs:2232` → Usage (`completions.rs:1621-1709`) | Works | Claude has no reply path (turn end only). C6-06. |
| Restart with pending work | `conversation.rs:185-212`; recovery list `:4468-4478`; journal `recoverOnly` (`application.rs:3015-3062`) → `:2102-2163` | Works | An orphan fresh destination after a crash is possible (C1-11). |
| A→B→A | `conversation.rs:595-641`, `:1642-1654`, `:762-794`, `:2641-2705` | Partly | C6-01, C6-07. |
| Same-tool model change | `sessions.rs:2360` → `conversation.rs:3289`; or a route through `resume_target` | Works | — |
| Side question | `sessions.rs:2636-2690` → `admit_native(side)` → `settle_side` | Works | — |
| Usage panel and budget pause | `completions.rs:1415-…`; `conversation.rs:4165-4545`; admission `:3421-3436`, `:2365-2377`, `:3645-3669` | Partly | C6-03, C6-05. |
| Older-history expansion | `completions.rs:1210-1212`, `:1239-1250`; `conversation.rs:1594-1600`, `:977` | Works | Edits and consent are reset. |

## 6. Requirement coverage (as amended)

| Requirement item | Status | Gap |
|---|---|---|
| Unified logical conversation and stable timeline | Partly | Ledger binding and segments exist. There is no logical row, and inactive members remain as trap rows (C6-06, C1-02, C1-11). |
| `@model`: search, disambiguation, chip, accidental-trigger guards | Met | Catalog age is not shown. |
| Cross-tool takeover, return resumes, missing content filled | Partly | C6-01, C6-02, C6-07. Cold non-Codex earlier members are omitted. |
| Body and attachments verbatim; handoff in a separate block | Met | — |
| Reservation, stop/cancel, queue order, approvals stay on their own thread | Met | Steering is disabled on managed threads (documented). |
| Rollback never silently sends to the old model, never sends twice; restart recovery | Met | C6-11 (rare). |
| Manual switch when quota is exhausted | Met | The switch is always manual. |
| Structured, previewable, editable handoff separating user text from inference | Partly | C6-01. |
| Automatic sizing with 32k/196k ceilings; never truncate the current input | Partly | C6-02. |
| History on demand; no repeated injection; privacy; no escalation | Partly | C6-07, C6-08, C1-10 (narrower settings not carried). |
| Cross-account transfers need explicit authorization | Met | Per-source labels; labels do not prove identity. |
| Per-turn, conversation and model attribution with separated sources | Met for managed conversations | C6-03. |
| No double counting | Met | — |
| Warning and pause; "no hard limit" stated | Partly | C6-03, C6-05. |
| Bounded, incremental, off the UI thread | Mostly | C6-04. |

## 7. How complete is the cross-tool handoff?

### Short conversation (32k ceiling)

The fresh destination receives one quoted JSON-lines block before the unchanged body. It contains:
- **User text:** every user message in the latest 192 items. Each is capped at 64 KiB, and oversized messages are cut to head and tail with a marker.
- **Assistant text:** the newest assistant message only, labelled unverified, at most 8 KiB.
- **Failures:** failed commands with exit codes and a tail of about 1.5 KiB.
- **Changes:** edits, moves and deletions, with at most 4 workspace-relative paths.
- **Commands:** other commands with exit codes (no output).
- **Plan:** the newest plan's entries, at most 12.
- **Other:** error notices, permission outcomes, stop reasons, and counts of historical attachments.
- **Earlier members:** included only if resident in memory or Codex.
- **Redaction:** best effort.
- **Order:** priority order, not chronological (C6-01).

### Long conversation (196k ceiling)

The same categories, drawn from:
- the latest 192 items, extended by 192 per explicit request up to 768;
- up to 4 earliest user messages from the first 128 entries;
- the last 32 items (128 KiB) of at most 4 earlier members.

The implementer's synthetic 700-item and 10,000-item runs selected about 40.9k estimated tokens. The real size depends on how much large pasted text the history contains.

### What is still lost

- Everything between the early goals and the window, unless the window is expanded.
- Every assistant explanation except the newest.
- Earlier plans.
- Edit and diff contents; only locations are kept.
- Output of successful commands.
- Results of reads and searches.
- Content of images and files; only counts are kept.
- Reasoning.
- Child sessions.
- Timestamps and chronology.
- Cold non-Codex earlier members, and members beyond the newest 4.
- Any inference about which assistant proposals the user accepted; this is deliberately not inferred.

A resumed member also keeps its own complete native history.

## 8. Residual risk (ordered) and the minimal final verification plan

1. **Live provider behavior of the managed path.** Run this on Windows with real CLIs, opt-in, cheap model, one prompt each, no retries:
   - a fresh destination for each of Claude, Codex and one ACP agent, checking that the access check passes against the real effective options;
   - acceptance: Codex `turn/start` reply, ACP prompt result, Claude turn end;
   - ACP error classes with and without updates;
   - Claude `modelUsage` on resume;
   - a near-window handoff (C6-02).

   **Pass:** no spurious "permissions changed", one native prompt per attempt, correct phase, no charge for a whole earlier session.
2. **Re-test after fixing C6-01 to C6-03.** Order tests; capacity tests with a synthetic 150k handoff to a 200k model; tests for automatic enrollment under a model limit.
3. **NAS same-core A/B against 1.0 (not done).**
   - Release builds, pinned to the same physical cores.
   - Measures: time to first send after launch with 0, 10k and 100k operations; preview and submit p50 and p95 with 1k and 30k-item members; first-message overhead against a direct send; peak memory of the process tree; extra provider tokens.
   - **Pass:** unbound paths within baseline noise; zero launches before consent.
4. **Real Windows interaction (not only fixtures):** `@` with IME and paste, a keyboard-only consent dialog, stop/cancel during the wait, restart with a pending reservation, quit and update protection, inactive-member UX.
5. **Installer on real Windows:** upgrade over 1.0 with existing state and threads, downgrade to 1.0 and upgrade again (ledger keeps membership), uninstall.
6. **CI parity on this tree:**
   - root `fmt --check` and clippy with `-D warnings --all-targets --workspace` on current stable;
   - workspace tests;
   - CPUI `fmt --check`;
   - web `check:i18n`, `typecheck` and `build`.
7. **Paired browser, 1.0 and 1.1 bundles:** sends to managed threads, queue edit/cancel/steer, interrupt semantics, visibility of the destination and the handoff (documented limitation C1-11).

## 9. Claims in the C5 response, the C5 amendment and `vm2-verification.md` that are wrong or overstated

- **C5-03, "Managed mutations wait asynchronously for membership readiness":** all sends, `setOption` calls and side questions wait, on every thread (`sessions.rs:1854`, `:2369`, `:2649`).
- **`API.md`, "An ordinary unbound send … skips the ledger":** true only once the ledger is ready.
- **C5 amendment, headroom:** it omits that a fresh destination has no headroom check, and that a resumed one reserves only 1,024 tokens. This contradicts D4 lines 172 and 195 without saying so.
- **UI label "Across conversations":** inconsistent with `API.md`'s "managed conversations"; the code matches the latter (C6-03).
- **`conversation.rs:847`, "Redact before taking the tail":** the code does the reverse.
- **C5-09, "synced before committing the reference":** true, but the sync happens inside the open transaction, not before it.
- **Lockfiles:** the "1.95-only" rationale applies to the root lockfile. The CPUI downgrades and the cssparser-macros change are unrelated to the 1.91 minimum.
- **Round counters:** `code-review.md` ("Next round: C6, the final round") and the C5 response ("five of six") are outdated, given the user's extension to twelve rounds.
- **Verified as accurate:**
  - Logs show 538 Linux passes (`c5c-suite`) and 668 Windows passes (51.91 s in `verified/log.txt`; another run of 50.74 s in `final/log.txt`).
  - "20 methods behind desktop authorization" is correct.
  - `vm2-verification.md` is correctly marked superseded.

## 10. What the change gets right

- Unbound threads keep their 1.0 send semantics, with only an in-memory membership check after the startup wait.
- Damaged ledgers fail closed for managed threads only.
- The preview no longer launches runtimes or replays transcripts.
- Approval is bound to a digest of fresh inputs.
- Exactly-once safeguards are layered: receipts, `one_dispatch`, single submission and the write-start trace.
- ACP rejection follows the design's clean-observation table.
- Accounting avoids double counting across cumulative, provider-split and late corrections.
- Bodies are staged with caps.
- Recovery paths exist for every held state, and the documentation is candid.

## 11. What I could not check

- **Builds, tests, clippy, rustfmt and live providers:** forbidden here, so pass counts are the implementer's record.
- **Real tokenizer counts and provider window or compaction behavior:** these decide the impact of C6-02.
- **CPUI SDK internals:** layout and virtualization.
- **The NAS:** not reachable from this review.
- **Real Windows interaction:** not possible here.
- **Server-applied effort:** not observable.