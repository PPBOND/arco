# Maintaining module boundaries

Start with one operation. Identify the request, the owner allowed to change state,
the result the caller observes, and what happens on cancellation or partial failure.
Keep the public contract stable across internal refactors.

## Where changes belong

| Responsibility | Entry point | Dependency boundary |
| --- | --- | --- |
| Protocol items, message text and search | [transcript](../../crates/arco-core/src/transcript.rs) | Pure projections over borrowed items. History readers and live indexing use the same text rules without opening a session. |
| Live thread ownership | [sessions](../../crates/arco-core/src/sessions.rs) | The thread owns its timeline. Queueing, event delivery and replay must preserve generation checks. |
| Conversation routing and accounting | [conversation](../../crates/arco-core/src/conversation.rs) | Admission, settlement, transfer approval and replay have separate responsibilities. The ledger writer serializes durable changes. |
| History synchronization | [history](../../crates/arco-core/src/history.rs) | Watch, scan, read and ingest operate under existing cancellation and batch budgets. |
| Search index | [storage](../../crates/arco-core/src/storage.rs) | SQLite and FTS encoding stay inside storage. Keep indexing and search terms consistent. |
| Workspace requests | [workspace access](../../crates/arco-core/src/service/workspace_access.rs) | Check project scope at the service boundary before repository work. Keep blocking I/O off the UI and async runtime threads. |
| Provider-specific facts | [Claude usage](../../crates/arco-agent-claude/src/usage.rs) | The adapter normalizes usage in both live events and stored history. Keep runtime names and response layouts inside the adapter. |
| Desktop replies | [application](../../apps/windows-cpui/src/application.rs) | Consume pending requests once. Check identity and revision before updating the active view. Keep validation, error recovery and successful delivery distinct. |
| Windows composer | [composer](../../apps/windows-cpui/src/chat/composer.rs) | One frame owns editable content until the draft and attachments are restored. Dispatch actions after restoration. |
| Thread search | [find](../../apps/windows-cpui/src/application/find.rs) | One result set owns cumulative ends and the current occurrence. A new query replaces both. |
| History presentation | [timeline](../../apps/windows-cpui/src/timeline.rs) | Map selection through row changes independently of stream ingestion. Bound layout work to visible rows. |
| Side chat | [side questions](../../apps/windows-cpui/src/side_questions.rs) | Keep transient overrides inside the panel. Preserve the parent thread and draft. |

## Reviewing a change

1. Give each fact one writer. A pending choice and a confirmed choice can legitimately
   differ. Document cache inputs, invalidation and lifetime beside the owner.
2. Name operations by action and object. Use one term per concept. A thread is a
   provider session, a conversation can span several threads, and an item ordinal
   belongs to one thread. Distinguish an ID, an ordinal, a row index and a byte offset.
   Include units such as `_bytes` or `_ms` where the type leaves them ambiguous.
3. Keep inputs visible at the call site. Borrow for synchronous reads and transfer
   ownership when a task outlives its caller. Give multi-field results domain names.
   Prefer private functions and narrow imports. Share a complete responsibility.
4. Separate validation, state changes and external effects. Preserve the existing
   order of writes, acknowledgements and retry decisions. Check that stale replies
   cannot overwrite newer state or cause an unconfirmed send to be replayed.
5. Aim for **600 lines per file** and **60 lines per function**. Split at meaningful
   decisions, ownership boundaries or independent computations. Keep transaction
   and lock lifetimes visible. Avoid forwarding layers, hidden state, shortened
   identifiers or denser formatting solely to meet a count.
6. Explain the invariant or failure mode behind a non-obvious choice. Keep comments
   next to the relevant code. Keep generated bindings and external formats stable.

## Size audit

The [standalone audit](../../scripts/architecture/src/main.rs) has its own Cargo
workspace. It adds no dependency to the product. Run from the repository root.

```powershell
cargo test --locked --manifest-path scripts/architecture/Cargo.toml
cargo run --locked --manifest-path scripts/architecture/Cargo.toml -- > sizes.tsv
cargo run --locked --manifest-path scripts/architecture/Cargo.toml -- --check crates/arco-core/src/transcript
```

For cross builds, run the compiled audit executable on Windows from the same root.
The default roots include `crates`, `apps/windows-cpui/src`, `apps/windows-cpui/tests`,
`apps/desktop/src-tauri/src`, `apps/desktop/src-tauri/build.rs` and
`scripts/architecture/src`. Pass specific files or directories to change the
scope. Output columns are kind, line count, path, start line and name. The
summary goes to standard error. Report mode lists all findings. `--check`
returns a failure for any finding in the selected scope.

Count physical lines, including comments and whitespace, from the Rust `fn` token
through the closing brace. Methods, nested functions, trait defaults and tests
count. Macro expansions and closures have no separate entry. The parser sees
source before feature selection. File totals include SQL embedded in Rust
strings and exclude standalone SQL. This measures source size only.

Compare the same roots before and after a change. Inspect large functions even
when the file meets its target. For every performance claim, record the workload,
build profile, baseline, candidate, machine and raw samples. Check results outside
the timed region. See [performance checks](../performance.md) and
[the testing guide](../../AGENTS.md#verify-the-changed-behavior).
