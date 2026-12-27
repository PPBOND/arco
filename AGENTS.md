# Working on Arco

Arco brings conversations from installed coding agents into one desktop app. Each agent manages its own account, permissions and transcripts. Arco owns the interface, session lifecycle, search index and access for paired devices.

**Windows, macOS and Linux render natively in Rust with CPUI.** Start at [the desktop entry](apps/desktop/src/lib.rs), which exports `arco_windows_cpui::run`. The window and Rust core share a process. The default desktop connector carries authenticated RPC in memory. Paired browsers use the [React client](apps/web) over HTTP and WebSocket. The two clients share a protocol and have separate rendering code.

## Find the right layer

| Change | Start here | Check alongside it |
| --- | --- | --- |
| Window, input, tray, updates | [Native desktop](apps/windows-cpui/src) · `lib.rs`, `shell.rs`, `native_updater.rs` | [Desktop lifecycle](docs/desktop.md), single instance, quit and recovery |
| Chat, composer, files, settings | [Native UI](apps/windows-cpui/src) · `chat.rs`, `composer_style.rs`, `workspace.rs`, `settings.rs` | [Design guide](docs/DESIGN.md), adjacent controls and keyboard focus |
| Opening a thread or streaming a reply | [Client transport](apps/windows-cpui/src/backend.rs) → [history loading](apps/windows-cpui/src/history_load.rs) → [timeline](apps/windows-cpui/src/timeline.rs) | Delayed replies, page boundaries, reconnect and selection |
| Session lifecycle, discovery, search | [Core](crates/arco-core/src) · `sessions.rs`, `registry.rs`, `history.rs`, `storage.rs` | [Architecture](docs/ARCHITECTURE.md), [CLI](crates/arco-cli) and account isolation |
| Agent capabilities or history formats | [Agent API](crates/arco-agent-api), `arco-agent-*` adapters and `arco-store-*` readers | [Agent notes](docs/agents) and [fixtures](crates/arco-core/tests/fixtures) |
| RPC, remote access, browser UI | [Protocol](crates/arco-proto), [server](crates/arco-core/src/server.rs), [browser UI](apps/web/src) | [API](docs/API.md), [security policy](SECURITY.md) and both clients |
| Windows SSH | [Session UI](apps/windows-cpui/src/ssh.rs) and [ConPTY](crates/arco-ssh-terminal) | Separate sessions, resize, paste, disconnect and child cleanup |

Read the linked guide before changing its layer. Trace one real interaction from input to the owning state and back to the visible result. Fix a shared rule once in its owner. Keep protocol translation in adapters, authorization in the core and presentation in each client. Preserve Arco's focus on conversations, review and remote access. Workflows that run agent sessions as steps, with review, send-back and human decisions, belong in Arco. Leave general-purpose editing to dedicated tools.

## Preserve user intent and data

- **Send exactly what the user submits.** Never inject instructions, tools, skills, MCP servers, wrappers or previous messages. The only exception is the tools for child sessions, which the user can turn off in the settings or for one conversation. Show restored drafts and voice transcripts in the composer before sending. Pass explicit choices through supported native options. Never replay an unconfirmed send on reconnect.
- **Label the messages that Arco sends.** A workflow the user configured may send its step instructions and review feedback into the sessions it runs. A conversation that may start child sessions may be told that a child it did not wait for has ended. Show each such message in the session with its source, and never put text that another agent wrote into it. Follow each agent's automation policy before running it as a step. See [Antigravity](docs/agents/antigravity.md).
- **Use installed runtimes.** Launch the configured agent binary. Leave installation, sign-in and agent credentials to the agent. Download optional voice models only on request. Never extract, copy or forward agent credentials. Keep remembered SSH passwords in Windows Credential Manager and out of preferences and logs.
- **Respect the source of each session.** Keep the originating account and data directory through discovery, open and resume. Open foreign stores read-only. Never checkpoint another application's SQLite WAL, repair its files or create configuration there. Keep Arco state under `~/.arco` or `ARCO_HOME`. Only explicit workspace actions may change project files or create worktrees. A child session also gets a worktree when its parent asks for one.
- **Enforce access in the core.** Keep remote access opt-in and authenticate every caller. A paired device may do what the host's own window may, so add no limits for remote clients. When a feature needs the host's files or programs, put it behind an RPC method instead of running it in the desktop process. Never return stored keys or credentials to any client, except in a file that it opens. Exclude tokens, prompts, private paths and raw logs from public reports.
- **Protect work in progress.** Keep approvals, queued prompts, running turns and background descendants alive. Preserve unread results during cache eviction. Confirm disruptive release, quit or update actions when work remains. Clean up owned process trees through Windows Job Objects or the Unix process-group watchdog.

## Keep the interface responsive

- Use agent capabilities to populate common controls. Respect whether planning and access are independent options or values of one mode. New conversations and child sessions ask nothing unless the user chose otherwise. Never replace that choice with broader access, except in the cases that [the security policy](SECURITY.md) names. A failed option change must restore the last confirmed value and leave the conversation usable.
- Open the newest page first. Load older pages on demand and preserve the viewport anchor, selection and draft. Check thread identity and request generation before applying delayed results. Keep errors and retries scoped to the affected operation.
- Keep blocking I/O, indexing and expensive parsing off the UI thread. Bound queues, caches and worker counts. Check total process-tree threads on constrained machines. Reuse measured layouts and render visible rows. Evaluate the cost of a whole stream or scroll through history. Repeated full scans, sorts or copies per item can make a linear task quadratic.
- Keep conversation, pending actions and answers prominent. Put tool traces, child sessions and review details one action away. Follow the [layout and interaction checks](docs/DESIGN.md) for narrow windows, scaling and long labels.

## Verify the changed behavior

Work from the repository root. Use PowerShell 7 on Windows. Honor the configured build host and target. For Windows cross-builds, compile on the designated host and execute the resulting binaries on Windows.

**The root Cargo workspace excludes `apps/windows-cpui`.** Its tests and lockfile are separate. Run `node apps/windows-cpui/prepare-sdk.mjs` before resolving desktop dependencies. Follow the [Windows build guide](apps/windows-cpui/README.md) for the product executable, test binaries and replay fixture.

| Scope | Focused verification |
| --- | --- |
| Core or adapter | Run the affected package and case with `cargo test --locked -p <package> <filter>`. Enable the features the behavior needs. Add a regression case using a fake agent. |
| Wire contract | Edit Rust types first. Run `cargo test --locked -p arco-proto`, review generated files under `apps/web/src/api/bindings`, update [the method catalogue](docs/API.md) and exercise both clients. |
| Windows UI | Run affected native tests and inspect rendered frames. Use `arco-desktop.exe` for startup, OS input, tray and installer checks. A fixture run covers only its simulated scenarios. |
| Browser or shared assets | Run `pnpm --dir apps/web check:i18n`, `typecheck` and `build` with the same directory flag. Inspect the affected browser flow. Rebuild browser assets before compiling a core that embeds them. |
| Performance | Reuse a comparable baseline. Match hardware, process affinity, data, build profile and window scale. Keep raw samples and separate RPC timing from visible response. See [performance checks](docs/performance.md). |
| Documentation | Check relative links and commands against tracked paths and manifests. Review the final diff with `git diff --check`. |

Use the [contribution guide](CONTRIBUTING.md) for broader checks. Report what ran, the build and environment, the result and any remaining gaps. Distinguish compilation, simulated tests and real interaction.

## Test safely

Use a disposable home and workspace. Isolate `HOME`, `USERPROFILE`, `ARCO_HOME` and agent-specific roots such as `CODEX_HOME`. Never use a real session store as a writable fixture.

Live CLI tests are opt-in and marked `#[ignore]`. Check detection with `arco agents` in a CLI build with the relevant features enabled. The ACP live tests accept `ARCO_ACP_DEVIN` and `ARCO_ACP_AGY` to select a specific executable. Live prompts spend subscription quota. Use the cheapest suitable model and at most a handful of tiny prompts without retry loops. Confine any permission-bypass test to a disposable directory under `.orchestra/`. For Devin ACP tests, use `--process-model in-process` and authenticate with `devin-browser` for each new process.

## Submit and release

- Write code, comments, engineering docs and commit subjects in English. Keep the main README and release notes in Simplified Chinese. Preserve localized READMEs and UI translations.
- Explain non-obvious constraints in comments. Handle errors at boundaries. Use `cargo add` or `pnpm add` for new dependencies, prefer versions at least a week old and review lockfile changes.
- Keep changes focused. Preserve other work, in-use artifacts and SDK edits. Clean up temporary build outputs you created when no longer needed. Never commit local SDK trees, profiles, secrets or private evidence. Use small imperative commits without AI attribution.
- **Delegated workers** stay within their assigned scope and propose shared contract changes to the coordinating session first. Workers must never access `~/ai-memory`, delegate to agent CLIs, commit, push or publish. Report changed files, tests and unresolved risks.
- Only the coordinating session may push with authorization. Verify the repository and branch first. Adding remotes, tagging and publishing releases require explicit authorization. Follow the [release checklist](docs/desktop.md#release-checklist) and keep the updater signing key on the maintainer's local machine.
