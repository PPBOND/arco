# C7 code review: Arco 1.1.0 conversation takeover (contracts, requirements, backward compatibility)

## 1. Identity evidence, fingerprints and worktree state

**Model ID in my system prompt** (quoted): "You are powered by the model named Opus 5.5. The exact model ID is claude-opus-5-5."

```
$ claude --version
2.1.346 (Claude Code)
$ printenv CLAUDE_EFFORT
max
```

- **Concrete model is Claude Opus 5.5:** confirmed as stated and as requested. At my final check, this session's local transcript had 124 api-request entries, and all 124 carry `"model":"claude-opus-5-5"`. Which model actually served the requests cannot be observed from here.
- **Effort is max:** confirmed as requested and sent. `CLAUDE_EFFORT=max`, and all 124 api-request entries carry effort `max`. Responses do not echo effort, so the effort the server applied cannot be observed.

**Fingerprints** were identical at the start and the end:

| Item | Value |
|---|---|
| HEAD | `d47a1dc2852aa2d6fee03e96546c2f3b40294087` |
| `git diff --binary \| sha256sum` | `77be9ed17c413a4297ddec33518ab59606e0492164bf1697e5b30586a68a5338` (81 files, +7406/−1136) |
| Core `conversation.rs` | `7687451a264348b32e069b312990900fdc4eda97dead7aaad50cd3e51a3308d3` (6633 lines) |
| Proto `conversation.rs` | `de982b583955d7c7abc75eebf2921fd58d21becda2cd329347429c718676a8cf` (317 lines) |
| `third_party/cpui/rustfmt.patch` | `72905ccea48a551e6131867eb1c935cddc2ea77398dbd30690a946f199580564` |
| `apps/windows-cpui/tests/rustfmt.toml` | `0ede1c6e4cdc242b6de97d202f3bf965aabdf079000d2e08b3c5fb72e0488ef5` |
| Design `docs/conversation-takeover.md` | `9139cd084ca884f99288ff46e7d14bcd0d8c2c525be77576fac090ba74999336` |

The brief abbreviates the patch hash as `72905cce…0580`, but the real value ends in `…0564`. The full value matches `c6-response.md:86` exactly, so the brief's suffix is a typo.

**`git status --short`, identical at start and end (87 lines):**
- 81 modified tracked files, from `Cargo.lock` to `docs/agents/claude-notes.md`.
- 6 untracked entries:
  - `apps/windows-cpui/tests/rustfmt.toml`
  - `crates/arco-core/src/conversation.rs`
  - `crates/arco-proto/src/conversation.rs`
  - `docs/conversation-takeover.md`
  - `docs/evidence/conversation-takeover/`
  - `third_party/cpui/rustfmt.patch`
- `git diff --check` is clean. None of the new files contain CR characters.

**Process deviation (my own):**
- I briefly wrote a helper awk script to `/tmp/c7review/hunks.awk`, outside the worktree. That breaks the brief's "create no files" rule.
- I deleted that file and its directory right away and used the same filter inline.
- Nothing inside the worktree was touched, as the unchanged fingerprints show. All other commands were read-only.

## 2. Verdict

**CHANGES REQUIRED**

- **Blocking:** none.
- **New major findings:** none.
- **New minor findings:** C7-01 to C7-07.
- **Why the verdict is still CHANGES REQUIRED:** three earlier major findings are carried over unresolved. They are only declared as limitations by the implementer; nothing records them as the user's decisions.
  - **C1-11:** no candidate isolation.
  - **C1-08:** cold earlier members are not filled in.
  - **C1-02:** the unified logical conversation is only a secondary segment view in Usage.
- **What would change the verdict:** if the user explicitly accepts these three as 1.1 limitations, recorded like the C5/C6 decisions, the current tree has no open blocking or major finding.

## 3. Recheck

### C6 findings

| ID | Status | Evidence | Still missing, or new defect |
|---|---|---|---|
| C6-01 (handoff order) | Resolved | Priority still selects. Output is sorted by `(Reverse(member_rank), ordinal, occurrence)` (`conversation.rs:1238-1240`). Member rank is set per source (`:2094-2105`). The new header says "oldest first within each source, current source last", and the old header is still accepted (`proto conversation.rs:261-266`). Test at `:5510`. | Members are ordered by membership insertion (`ORDER BY rowid DESC`, `:1864-1872`), not by visit time. A revisited member's first and second visits are grouped together. Declared in amendment 1; acceptable. |
| C6-02 (capacity) | Resolved, as amended | `handoff_capacity` (`:777-802`) matches amendment 2 exactly: 32k when the window or occupancy is missing; a quarter of the window reserved (at least 16k, at most half); 64 tokens; ÷1.25; minus the body. A window reported for another model is discarded (`:804-823`). Applied for cross-tool switches (`:1989-1995`) and rechecked at submit (`:2547-2555`). I re-derived the C6 response's 85,948 figure. | No live provider check (declared). |
| C6-03 (budget scope) | Resolved per the user's decision (managed only) | Labels "Managed conversations only" (`completions.rs:1958`, `:2077`). Managed versus visible counts (`:2083-2088`, `storage.rs:449-476`). Enrollment note (`completions.rs:1803-1804`). | The side effects of enrollment are not disclosed, and enrollment cannot be undone (C7-06). The coverage count scans every visible root each time Usage opens (on demand; unmeasured). |
| C6-04 (ledger readiness) | Partly | Membership is seeded from `state.json` (`conversation.rs:96-117`). A read-only member index is published before the full open (`:1544-1585`). Unbound callers wait only for `indexed` (`:1586-1598`). A clean flag skips `quick_check` (`:181-195`, `:227-228`). Clean finish at shutdown (`:1600-1608`). | Rollback on an unbound thread still waits for the full open (C7-02). Shutdown waits for it too (C7-03). The incremental vacuum frees at most one page (C7-01). The test (`:5680-5709`) flips flags only; it never reads an existing ledger file. |
| C6-05 (size in consent dialog) | Resolved | The dialog shows the size, spare allowance, free target space, work reserve and a warning (`completions.rs:1221-1235`), and updates the warning after edits (`:1265`). The warning is latched in the receipt transaction and notified after success (`conversation.rs:2871`, `:2906-2912`, `:4707-4730`). | — |
| C6-06 (inactive member) | Resolved on the desktop | Desktop-only `activeMember` (`conversation.rs:1710-1727`, `rpc.rs:487`). The CPUI asks for it on selection (`lib.rs:406-417`) and offers "Go to active member" (`completions.rs:1093-1118`). | Paired clients receive texts that point to the desktop-only Usage panel (C7-07). |
| C6-07 (repeated excerpts) | Resolved | An excerpt key is derived from the original evidence (`:1160-1168`, `:1213-1228`). Extraction skips a delivered `excerpt/` key (`:1426-1434`). Approved anchors use the key (`:1468-1471`). | — |
| C6-08 (secret in failure tail) | Resolved (best effort) | `safe_log_tail` redacts up to 256 KiB before cutting, and drops output that keeps an orphan `-----END … KEY-----` (`:966-989`). Used for the session projection (`sessions.rs:201-206`) and for excerpts. | Detection remains heuristic (declared). |
| C6-09 (fork overlay write) | Resolved | On an overlay write failure, the native fork stays attached and the error is logged (`sessions.rs:973-987`). This matches 1.0. | There is no repair path for the missing ancestry (declared). |
| C6-10 (reservation conflict) | Resolved | `check_reservation_clear` runs before staging (`conversation.rs:36-52`, `:2243-2258`). Test at `:5779`. | — |
| C6-11 (ledger write fails after takeover) | Mostly | The local transaction is retried once (`:4697-4705`, used at `:2766-2875`). On failure, membership and a pending binding are kept, and DeliveryUnknown is returned (`:2876-2903`). Repair runs on the next ledger access (`:1799`, `:4639-4695`). | On that failure path, `track_submission` is skipped (`:2913` is never reached), so a late ACP rejection or receipt is lost. Recovery stays manual and conservative. Repair from the failure path uses the connection mutex without the fair writer permit (`:2897`). That is safe, but differs from the design. |
| C6-12 (CI checks) | Resolved per the implementer's records | Logs: format exit 0, clippy exit 0, suite exit 0, MSRV 279/0. The formatting pass is cosmetic apart from the items in §5. The SDK patch is formatting only: all 13 hunks are token-identical, one only adds closure braces. | Root clippy and tests ran on Linux only. CI's `windows-latest` and macOS jobs lint and test platform-specific code that was not checked (§9). Build documentation is stale (C7-05). |

### Earlier findings still open after C6

| ID | Now | Evidence and what is still missing |
|---|---|---|
| C5-03 | See C6-04 | — |
| C5-05 | Mostly | Resident and Codex-paged sources are covered (`sessions.rs:513-640`). Cold non-Codex members are omitted with a warning (declared). |
| C5-06 | Mostly (unchanged) | `operations` is held while `admit_native` waits for the writer permit (`sessions.rs:1838-1870` → `conversation.rs:1767-1776`). |
| C5-07 | Mostly (unchanged) | `invalidate_coverage` filters `source=?1 OR target=?1` with no index on `source` (`:4359-4364`). Rare path. |
| C5-08 | Resolved | — |
| C5-09 | Mostly (declared) | The file write and sync still run inside the IMMEDIATE transaction (`:315-363`, called at `:2669` and `:3780`). |
| C4-08, C4-10, C3-06, C2-04, C2-14, C2-17 | Mostly (unchanged or declared) | No regressions found. |
| C2-02 | Mostly | One cached preview for 90 s, with approval bound to the digest (`:2069-2142`, `:2170-2184`). |
| C2-06 | Mostly | `prepareResend` restores a draft only; it never resends (`rpc.rs`, `prepareResend` arm). |
| C1-02 | Partly; open major (declared) | `API.md` accurately documents the implemented subset. The user-visible "one stable timeline" exists only as segments in Usage (`completions.rs:2330-2385`). |
| C1-03 | Mostly | No reset journal. Reset is offered only when the store is damaged (`conversation.rs:1616-1633`); see C7-06. No backup before migration (acceptable: 1.0 has no ledger). |
| C1-05 | Mostly | In-memory polling every 200 ms for up to 23 h (`:2261-2289`). |
| C1-06 | Mostly resolved | — |
| C1-08 | Partly; open major (declared) | Earlier members contribute only resident or Codex tails, at most 4 × 32 items (`:2036-2054`). |
| C1-09 | Mostly resolved | Now that C6-01 is fixed, the order is right. |
| C1-10 | Mostly | Destination defaults are shown and approved. Access is checked before the write. Narrower source settings are not carried over. |
| C1-11 | Not resolved; open major (documented) | `SECURITY.md:60`. |
| C1-12, C1-14 | Mostly | `chooseRoute` exists. Generic busy texts remain, and no steer notice is shown (C7-06, C7-07). |
| C1-15 | Mostly | See §7. |

### C6 design amendment

- **Point 1 (order):** the implementation matches. The "no global clock" limit is stated.
- **Point 2 (sizing):** the implementation matches exactly. The amendment now defines the work reserve and the 64-token margin. D4's "avoid automatic transfer under uncertainty" is not formally superseded, but each transfer needs explicit consent and uncertainty is shown. Acceptable.
- **Point 3 (managed-only model policies):** states the departure from D4 explicitly and is implemented.
- **Point 4 (recovery and shutdown):**
  - "A cold operation may wait for that set" is not quite true: rollback waits for the full recovery (C7-02).
  - "Use incremental reclamation" is ineffective (C7-01).
  - The local-only retry is implemented.

### Declared remaining limits in `c6-response.md`

These are acceptable as declared:
- C6-01: no global timeline across providers.
- C6-02: capacity checked with synthetic arithmetic only (needs a live check before release).
- C6-03: the coverage count is a local snapshot.
- C6-07: edits cannot prove delivery.
- C6-08: redaction is heuristic.
- C6-09: ancestry repair.
- C6-11: a dual-store failure is guarded in memory only.
- C6-12: the SDK's documentation warnings.
- Recovery bodies are synced inside the transaction.

These are understated:
- **C6-04, "During a cold start all callers can still wait for the membership index":** rollback and shutdown wait for the full open, including the integrity check (C7-02, C7-03). "Large-ledger startup timing is outstanding" must be measured.
- **C1-02, C1-08 and C1-11:** acceptable only as explicit release-note limitations accepted by the user. Until then they remain open majors (§2).

## 4. New findings

### C7-01 · Minor · The "incremental vacuum" reclaims at most one page per call

**Where:**
- Startup: `conversation.rs:232`, `PRAGMA wal_autocheckpoint=512; PRAGMA incremental_vacuum(128)`.
- Shutdown: `:1605`, `PRAGMA incremental_vacuum(128);UPDATE …;PRAGMA wal_checkpoint(PASSIVE);`.
- Both go through `execute_batch`.

**Trigger:** every ledger open and every clean shutdown.

**Evidence (confirmed facts):**
- rusqlite 0.43.0's `execute_batch` calls `stmt.step()` exactly once per statement and tolerates a returned row (`rusqlite-0.43.0/src/lib.rs:559-580`, `statement.rs:866-872`).
- In the bundled SQLite, `PragTyp_INCREMENTAL_VACUUM` emits `OP_IncrVacuum` → `OP_ResultRow` → loop (`libsqlite3-sys-0.40.0/sqlite3/sqlite3.c:146170-146183`). So the first `SQLITE_ROW` arrives after one page is freed, and the statement is then finalized.
- `auto_vacuum=INCREMENTAL` is set only for newly created stores (`conversation.rs:178-180`). Older stores get no reclamation at all.

**Consequence:**
- C6 claims "Clean shutdown attempts incremental vacuum", and amendment 4 says "Use incremental reclamation". In practice the file practically never shrinks.
- Freed pages are reused, so there is no unbounded growth, but the C6-04 storage fix does not work as described.

**Fix:** step the pragma until done. For example, prepare `PRAGMA incremental_vacuum(128)` and drain its rows, or loop a single-page pragma 128 times. Add a test that checks `PRAGMA freelist_count` drops by more than one.

**Verification gap:** a unit test on a store with more than 128 free pages.

### C7-02 · Minor · Rollback on an unbound thread still waits for the full ledger open, while holding the thread's `operations` lock (C6-04 residue)

**Where:**
- `sessions.rs:2525-2534`: the route gate, then `operations`.
- `:2569`: `core.invalidate_coverage(...)`.
- `conversation.rs:4350-4354`: `ledger_ready().await` comes before the membership check.

**Trigger:** after launch with a dirty, legacy or large ledger, the user rolls back any thread, unbound ones included, before the background open finishes.

**Evidence (facts):**
- Every other unbound path uses `membership_ready`, which waits only for `indexed` (`sessions.rs:1838`, `:2378`, `:2656`).
- `invalidate_coverage` waits for full readiness: `quick_check`, migrations, `reconcile_startup` and blob reaping.
- Meanwhile the thread's sends, interrupts and queue cancels wait behind `operations`.

**Consequence:** a 1.0 operation now depends on work that grows with ledger size. This contradicts the C6 response ("separates unbound actions from integrity and recovery") and amendment 4.

**Fix:**
- In `invalidate_coverage`, return early with `if !self.membership_ready(&thread).await { return Ok(()) }`.
- Run it before taking `operations`.

**Verification gap:** time a rollback right after launch with a large, dirty ledger.

### C7-03 · Minor · Shutdown waits for the background ledger open, inside the existing 5 s window

**Where:**
- `conversation.rs:1600-1608`: `finish_ledger` begins with `ledger_ready().await`.
- `service.rs:851-855`: `Core::shutdown` now ends with `finish_ledger()`.
- `server.rs:365-370`: the 5 s timeout, and the log line "Timed out shutting down agents".
- `backend.rs:603-608`: the CPUI awaits `shutdown.stop()` with no timeout of its own.

**Trigger:** quitting soon after a launch that is running `quick_check` (after an unclean exit, a CLI invocation or an update) on a large ledger.

**Evidence:**
- **Fact:** quitting can take up to 5 s longer than in 1.0, and the timeout logs a misleading agent message.
- **Fact:** the CLI's `Core::new` also starts the ledger open (`arco-cli/src/main.rs:77`) and marks the store dirty, so the next desktop launch runs `quick_check` again.
- **Inference:** `start_ledger` has no unwind guard (`:1549-1580`). If the open thread panics (for example, a poisoned lock), `ready` is never set, and if the early index was not published, neither is `indexed`. Every `membership_ready` caller would then wait forever. I found no reachable panic.

**Consequence:** a regression in quit latency during a narrow window, plus a robustness gap.

**Fix:**
- If the ledger is not ready at shutdown, skip `finish_ledger`; the store stays dirty, which is correct.
- Use a guard that sets `indexed` and `ready`, with `damaged = true`, if the open thread unwinds.

**Verification gap:** quit timing with a dirty 100k-operation ledger.

### C7-04 · Minor · `threads.cancelQueued` and `threads.editQueued` now queue behind `operations` on unbound threads, which changes their 1.0 contract

**Where:** `sessions.rs:2114-2129` takes `self.operations.lock().await` for every thread. In 1.0, `cancel_queued` was synchronous and returned busy "This message is being sent." while steering (HEAD `sessions.rs:1555-1564`).

**Trigger:** cancelling or editing a queued entry while `steer_queued` (`:2155-2156`) or a drain or send holds `operations`.

**Evidence (fact):**
- The `steering_queue` busy check is now unreachable for concurrent callers.
- Callers wait for the steer or send to finish (including any auth recovery), then get `false`/`not_found` or a removal.
- `API.md:58-59` still promises `busy` while steering.

**Consequence:** a timing and contract change for 1.0 paired clients. No data loss.

**Fix:** take `operations` only when the entry has a ledger sequence or the thread is managed. Otherwise keep the 1.0 synchronous path. Update `API.md` either way.

**Verification gap:** a WebSocket fixture that edits during a slow steer.

### C7-05 · Minor (documentation and tooling) · The SDK formatting patch is undocumented, and an existing checkout can no longer return to 1.0

**Where:**
- `prepare-sdk.mjs:10-12`, `:17-21`, `:36`, `:42` now apply `rustfmt.patch` and pin tree `3f86b5bc…`.
- `apps/windows-cpui/README.md:30` still lists two patches and tree `3cabd194…`.
- `third_party/cpui/README.md:3-7` still names two patches.

**Evidence (fact):**
- The script edits a pristine 1.0-prepared SDK in place, and refuses (does not modify) a tree with local edits. That respects AGENTS.md's "Preserve … SDK edits".
- Afterwards, 1.0's script rejects the formatted tree ("The SDK differs from the pinned, patched source…").

**Consequence:**
- AGENTS.md sends contributors to the Windows build guide, which is now stale.
- Switching an existing checkout back to 1.0 requires deleting `.orchestra/cpui-sdk`, and this is not documented.

**Fix:** update both READMEs with the patch, its purpose (root `cargo fmt --all` formats path dependencies) and the new tree, and note the downgrade step.

### C7-06 · Minor · Enrollment changes thread behavior silently and cannot be undone

**Where:**
- `conversation.rs:4534-4590`: `setBudget` enrolls even when both `limit` and `warning` are empty.
- `completions.rs:1803-1804`: the only disclosure is "Save a conversation policy or switch models to enroll it".
- `conversation.rs:1616-1633`: a reset challenge exists only for a damaged store.
- `sessions.rs:1945-1950`: managed threads turn steer into queue, with no notice.
- `chat.rs:1974-1989`: the CPUI still offers steer mode.

**Trigger:** the user saves an empty conversation policy, or switches models once.

**Evidence (facts):** after enrollment, the thread changes permanently:
- No mid-turn steering, and no notice that steer became queue.
- Stop holds the queue instead of clearing it.
- Paired sends must carry `clientMessageId`.
- Paired devices can only edit their own queue entries.
- The thread is subject to ledger recovery.

There is no unenroll action. D4's "Reset managed conversations" exists only as recovery from damage.

**Consequence:** a 1.0 thread's behavior changes without disclosure, contrary to "compatible with existing threads" and D4 (which requires a notice for an ineligible steer).

**Fix:**
- Do not enroll when both fields are empty.
- Disclose the managed behavior before enrolling.
- Show a notice when steer is converted to queue.
- Consider an explicit unenroll or reset for idle threads.

### C7-07 · Minor (wording and paired clients) · Busy texts and documentation do not match paired-client reality

**Where:**
- `conversation.rs:30-35` and `:61-64` say "Open Usage…", and these texts reach paired browsers through `threads.send`.
- `sessions.rs:1857-1863`: "Held messages are waiting" lacks D4's "Discard your held messages or continue on the desktop".
- `API.md:61` says "Unbound threads clear native queued input". An unbound source with a pending reservation holds its queue instead (`sessions.rs`, `interrupt`: `state.managed || held`).
- `SECURITY.md:60` says a paired caller can "discard an entry held solely by stop". The code checks only the `queue_stopped` flag (`sessions.rs:2131-2146`).

**Consequence:** misleading guidance for paired 1.0 and 1.1 browsers. Behavior is correct.

**Fix:** use client-neutral texts with the design's guidance, and correct the two documentation sentences.

### Areas examined with no findings

**Contracts:**
- `PROTOCOL_VERSION` is unchanged. `arco-proto/src/rpc.rs` and the web bindings are unchanged. The `queue` event already existed in 1.0; only its documentation was added.
- All 21 `conversations.*` arms call `client.desktop()?` first. Local versus remote is decided by `Client::Local` / `Client::Remote`.
- The DTOs are camelCase, the Phase enum is closed, and `Section` has single-word fields only.

**1.0 behavior and data:**
- Unbound send, steer, interrupt (without a reservation), setOption, side questions and fork keep 1.0 semantics once the member index is ready.
- `state.json` stays compatible both ways: container-level `serde(default)`, no `deny_unknown_fields`, and new fields skipped when empty.
- After a 1.0 rewrite, membership is restored from SQLite (`conversation.rs:133-152`).
- Foreign stores stay read-only.
- The single-owner `core.lock` prevents a second Core, including the CLI (`home.rs:130-134`, `:491-505`).
- Claude's `context_used` and the File-hint documentation match code; the File-hint filtering already existed in 1.0.

**Sending exactly what was submitted:**
- The handoff is a separate first block (`:2561-2567`). The body is never edited by Core.
- The CPUI removes only the exact `@model` span (`completions.rs:970-976`).
- Images are refused when the target cannot accept them (`:2524-2530`).

**Version metadata and lockfiles:**
- Version 1.1.0 is consistent in all manifests, Tauri, the web package and both lockfiles.
- The MSRV 1.91 and the dependency downgrades match the C6 analysis.

## 5. Pre-existing files changed in this diff

| File | Classification | Evidence |
|---|---|---|
| `crates/arco-core/src/history.rs` | Cosmetic plus lint | Import order. `if is_codex(id) { if !paths… }` becomes `&&` (`:675-695`); there is no else branch, so the result is identical. |
| `crates/arco-core/src/history/native.rs`, `native/codex.rs`, `native/codex/cache.rs`, `native/deepseek.rs`, `links.rs`, `live_index.rs`, `option_restore_tests.rs`, `registry/antigravity.rs`, `server/tailscale.rs`, `updater.rs`, `workspace/review.rs`, `tests/fixtures/*.rs`, `tests/websocket.rs` | Cosmetic | Import reordering to the 2021 style only. The 1.0 base was formatted in 2024 style, but the root edition is 2021. |
| `crates/arco-core/src/workspace.rs` | Cosmetic | Rustfmt of previously unformatted code, including the `#[cfg(windows)]`/`#[cfg(unix)]` `open_inline_image`. Token-identical. |
| `crates/arco-core/src/storage.rs` | Cosmetic plus intended addition | Imports. New `root_coverage` (`:449-476`), used only by Usage (C6-03). |
| `crates/arco-core/src/service.rs`, `sessions.rs`, `server/rpc.rs`, `home.rs`, `lib.rs` | Intended feature changes plus cosmetic | Covered above. Unbound behavior changes are listed in C7-02, C7-03 and C7-04. |
| `crates/arco-agent-api/src/blocking.rs`, `jsonrpc.rs`, `wirelog.rs`, `process/windows.rs`, `tests/transport.rs` | Cosmetic | Imports and one closure reflow. |
| `crates/arco-agent-api/src/process/descendants.rs:88-90` | Behavior change (intended) | Unix forced termination now signals the leader first (`.rev()` removed). Introduced and disclosed in C3; reviewed in C4. |
| `crates/arco-agent-codex/src/catalog.rs`, `mapping.rs`, `tests/fake_app_server.rs`; `arco-agent-claude/src/events.rs`, `history.rs`, `tests/fake.rs`; `arco-agent-acp/src/devin_history.rs`, `kiro_history.rs`, `tests/fake_acp.rs`; `arco-store-sqlite/src/lib.rs`; `arco-store-antigravity/src/lib.rs` | Cosmetic | Imports and reflow. Token-identical. |
| `crates/arco-store-antigravity/src/store_tests.rs:866` | Lint, test only | `&[x.clone()]` becomes `std::slice::from_ref(&x)`; equivalent. |
| `apps/desktop/src-tauri/src/core.rs` | Behavior-preserving refactor plus lint | Imports split into single paths so the file satisfies both the 2021 (root) and 2024 (CPUI `#[path]` include) styles. `trigger: Option<…>` with `take()`, and `stop()` calls `stopped()`; equivalent. `desktop_connector` is `#[cfg(windows)]`; on other platforms it was always `None`, and its only reader is Windows code (`backend.rs:506-510`). |
| `apps/windows-cpui/tests/controls.rs`, `tests/document.rs`, `src/image_viewer_tests.rs` | Cosmetic, tests | Reflow under the new `tests/rustfmt.toml` (`chain_width = 80`). |
| `apps/windows-cpui/src/sidebar.rs`, `ssh.rs`, `workspace_files.rs`, `workspace_review.rs`, `workspace.rs`, `settings.rs:963-966`, `project_picker.rs` | Behavior change (intended, user-requested) | Context menus gain icons, separators and a new item order; enable conditions are equivalent. Markdown split layout and preview header layout (`workspace.rs`). A trimmed segmented label. Menu height. Not formatting: these are the "later user requests" recorded in `c5-response.md:5` and `code-review.md:473`. The brief lists some of them as formatting-pass files. |
| `apps/windows-cpui/src/drafts.rs`, `document.rs` | Intended feature changes | Recovery journal for `conversations.submit`; collapsed handoff note. |
| `apps/windows-cpui/prepare-sdk.mjs`, `third_party/cpui/rustfmt.patch`, `tests/rustfmt.toml` | Tooling, formatting only | The patch is applied only to the exact pinned tree and verified afterwards; local edits are preserved. Documentation is stale (C7-05). |

## 6. Requirement coverage (as amended)

| Item | Status | Evidence | Gap |
|---|---|---|---|
| Unified logical conversation, one stable timeline | Partly | Route, member and segment tables (`conversation.rs:439-488`); Usage segments and paging (`completions.rs:2330-2385`) | No single logical row (C1-02, C1-11). |
| Compatibility with threads, accounts, projects, worktrees | Mostly | Unbound paths are unchanged after the index is ready; account is checked at dispatch (`:2516-2523`) | C7-02, C7-03, C7-04. |
| Same-tool model change; cross-tool switch | Met | `resume_target` (`:2948-3012`); `start_with_delivery(…, true)`; per-adapter `validate_takeover` | — |
| Switching back resumes; missing content filled in | Partly | Native resume; delivered anchors | Cold non-Codex earlier members (C1-08). |
| `@model`: search, disambiguation, chip, accidental-trigger guards | Met | `completions.rs` trigger tests (`:954-980`) | Catalog age is not shown. |
| Body and attachments verbatim; separate handoff block | Met | `:2561-2567` | — |
| Takeover records, reservation, stop/cancel, queue order, approvals stay on their own thread | Met | `wait_for_turn`; `interrupt`; `resume_takeover`; `route_ready` | Polling (C1-05). |
| Failure rollback never silently sends to the old model or twice; restart recovery | Met | `one_dispatch` index; receipts; `submit_once`; `reconcile_startup`; pending binding | C6-11 late-reply residue. |
| Manual takeover when quota is exhausted | Met | Switching is always manual | — |
| Structured, editable handoff separating user text from inference | Met | Section kinds; "Assistant · unverified"; editor | — |
| Automatic 32k/196k sizing fitted to capacity; never truncate the current input | Met | `handoff_capacity` | Live check pending. |
| History on demand; no repeated injection; privacy; no escalation | Mostly | History pages; `strip_prior_handoffs`; excerpt keys; redaction; access check before the write | C1-11. |
| Cross-account explicit authorization | Met | `approvedSources` per earlier source (`:2441-2451`) | Labels do not prove identity (disclosed). |
| Per-turn, conversation and model attribution, sources separated, no double counting | Met for managed conversations | Usage turns, models, partial, gaps | Managed-only scope (user decision). |
| Warning and pause; "not a hard cap" stated | Met | `completions.rs:1968`; `API.md` | — |
| Bounded, incremental, off the UI thread | Mostly | Bounded windows; `spawn_blocking` | C7-01, C7-02, C7-03; O(roots) coverage count when Usage opens. |

## 7. Wrong or overstated claims

- **C6 response, C6-04:** "Early membership readiness separates unbound actions from integrity and recovery." Rollback waits for full recovery (C7-02), and so does shutdown (C7-03).
- **C6 response, C6-04, and amendment 4:** "attempts incremental vacuum" / "Use incremental reclamation." At most one page per call (C7-01).
- **`API.md:58-59`:** `busy` while steering. The callers now wait instead (C7-04).
- **`API.md:61`:** interrupt "clears" unbound queues. Not when a takeover reservation is pending (C7-07).
- **`API.md` `threads.send` row:** the explicit 1.0 description of held-queue behavior was replaced by "retain native … behavior", which loses information.
- **`SECURITY.md:60`:** "held solely by stop". The code checks a flag only (C7-07).
- **`apps/windows-cpui/README.md:30` and `third_party/cpui/README.md`:** a stale tree and an incomplete patch list (C7-05).
- **The C7 brief:** it describes `workspace.rs`, `ssh.rs` and `sidebar.rs` as formatting and lint changes. They contain intended, user-requested UI behavior changes (§5).

## 8. What the change gets right

- Unbound threads are isolated from the ledger behind an in-memory member set and a fast early index.
- Damaged ledgers fail closed for managed threads only.
- Exactly-once safeguards are layered: receipts, the `one_dispatch` index, `submit_once`, the write-start trace, and a local-only retry after a native success.
- The handoff is now chronological, sized to the destination with a work reserve, shown with its headroom, and never trims the body.
- The SDK patch is verified, formatting only, and refuses to touch modified trees.
- The pre-existing 1.0 files changed in this diff are cosmetic, apart from the documented exceptions in §5.

## 9. What I could not check

- **Builds, tests, clippy, rustfmt, Node and live providers:** forbidden here. Pass counts are the implementer's records and logs.
- **Root clippy and tests on Windows and macOS:** never run. CI's `windows-latest` job also lints the desktop crate's Windows-only code and runs the Edge smoke test.
- **The SDK checkout:** absent from this worktree, so I could not inspect the SDK's `rustfmt.toml` or verify that tree `3f86b5bc…` is reached.
- **Read-only WAL behavior** of the early member index after an unclean exit: not tested (inference: SQLite can rebuild the WAL index when it can write the `-shm` file).
- **Large-ledger startup, rollback and quit timings; paired 1.0/1.1 browser behavior; real Windows input, installer and upgrade/downgrade:** not possible statically.
- **The effort the server actually applied:** not observable.