# Arco architecture

For the source layout, ownership rules, naming conventions and size audit, see
[Maintaining module boundaries](rules/design.md).

## Clients and core

```mermaid
flowchart TD
    Native[Windows, macOS and Linux CPUI window] -->|Authenticated desktop connector|Core[arco-core]
    Web[Remote web client] -->|HTTP and WebSocket|Core
    Core --> Index[SQLite and FTS5]
    Core -->|Read only|History[Native agent history stores]
    Core -->|stdio and owned process trees|Agents[Installed Claude, Codex and ACP runtimes]
```

The desktop app and `arco serve` use the same Rust core. [The desktop entry](../apps/desktop/src/lib.rs) starts CPUI and the core in one process. The [native backend](../apps/windows-cpui/src/backend.rs) uses an authenticated in-memory connector. Paired browsers load the React client over HTTP and use WebSocket for RPC. Both transports share the [protocol](API.md) and core authorization rules.

The [desktop guide](desktop.md) covers single-instance activation, the tray, startup at sign-in and the diagnostic transport. The [SSH terminal](../crates/arco-ssh-terminal) runs on Windows using ConPTY. Its passwords, when explicitly saved, live in Windows Credential Manager.

## Data directory

Arco keeps its application files under `~/.arco`. Set `ARCO_HOME` to choose a different root.

- `core.lock`: an operating system lock held for the lifetime of the core. Each data directory has one owner. To run a desktop or CLI build alongside another core, give each a different `ARCO_HOME`.
- `config.json`: `Settings` from `arco-proto`.
- `state.json`: local bootstrap token, session token hashes, paired devices, per-device preferences, thread and project overlays, cached agent options and official rate-limit snapshots.
- `index-v7.db` holds the rebuildable search index, link evidence, cached thread options and the last history of each conversation that only an agent's own process can give. [Storage](../crates/arco-core/src/storage.rs) defines the current generation in `INDEX_FILE`. Earlier generations are left untouched.
- `raw/<sha256(thread-id)>.jsonl`: wire log of each session attached in Arco (4 MiB per-session ring cap preserving the launch/handshake prefix; `spawn` env values and Codex `config/read` replies redacted).
- `logs/core.log`: Arco's own diagnostic log (256 KiB rolling window).
- `agents/<harness>-<name>`: account folders of agents added in Arco. The agent's own program writes them.
- `worktrees/<id>/<repository>`: Git worktrees created on request for a new thread (`workspace.createWorktree`). Git registers each one in its repository, so it lists with that repository's worktrees.
- `reviews/`: workspace review notes. The core keys the atomic JSON files by canonical workspace or Git worktree, path, and view type. Each note retains its snapshot fingerprint and source range.

Arco also reads one optional file it never writes: `rate-limits.json`, a rate-limit feed that a separate local tool may keep up to date. Arco watches it and parses at most 512 KiB of it. Missing or malformed files are ignored, and entries for unknown agents are dropped.

```json
{ "version": 1, "updatedAt": 1796246350012,
  "agents": { "codex": { "source": "Shown as the source", "override": true, "updatedAt": 1796246354535,
    "limits": [ { "label": "5h", "usedPercent": 8.5, "resetsAt": 1796255130000, "detail": "Optional second line" } ] } } }
```

The core resolves each agent's limits with one rule. An entry with `"override": true` always wins. Otherwise the newer of the agent's own reading and the feed entry wins, and either one fills in when the other is missing. Fetching quota with an agent's credentials belongs to that separate tool; Arco itself only runs an agent's own read-only quota command (for example `agy usage --json`).

See [SECURITY.md](../SECURITY.md) for the full local data boundary, redaction rules, and paired-device restrictions.

## Agent adapters

Adapters implement `arco_agent_api::Agent` and emit `SessionEvent`s. The core assigns item ordinals and produces the UI's `arco_proto::ThreadEvent`s. A multiplexed session's raw log contains the process launch, handshake, and wire traffic for that session.

Detection: a binary is looked up in `Settings.agents[id].binaryPath`, then `PATH`, then well-known install locations (npm global shims are resolved to the real executable; the Claude desktop app's bundled `claude` and Devin Desktop's bundled `devin` are fallbacks). Detection never installs or downloads anything.

The Linux AppImage uses system desktop libraries. Agent processes and the workspace's Git, system file opener, editor, and terminal commands inherit the host environment with AppImage mount paths removed. Paths outside the bundle and configured agent environment overrides remain available.

### Agents, harnesses and accounts

A harness is a program such as Claude Code or Codex. An agent is a harness with an account folder and a name. Claude Code finds its sign-in, settings and conversations through `CLAUDE_CONFIG_DIR`, Codex through `CODEX_HOME`, and Antigravity through the argument `--gemini-dir`. These three can therefore run several agents, each with its own processes, history, model choices and rate limits. Every other harness runs one.

- **IDs.** The harness's own agent has the harness's ID. An added one is `claude-`, `codex-` or `antigravity-` and 16 hex digits from a digest of the canonical folder, so another spelling of the path cannot add it twice and a new name changes nothing. Use [`harness_of`](../crates/arco-proto/src/lib.rs) instead of comparing agent IDs with a harness.
- **Folders.** The harness's own agent takes the variable from its Arco settings, then an inherited one, then `~/.claude`, `~/.codex` or `~/.gemini`. Arco reads `ANTIGRAVITY_GEMINI_DIR` for Antigravity and passes the folder on as an argument. An agent session passes its variable to the programs it starts. If Arco inherits a folder that belongs to an added agent and the usual folder does not, the harness's own agent uses the usual folder and passes it to its runtime, so the added agent stays. An added agent whose folder is missing, leads elsewhere or becomes the own agent's folder leaves the [registry](../crates/arco-core/src/registry/accounts.rs). Its sessions cannot be opened, so lists, search and project counts hide them. Arco keeps their index rows and shows them again when the folder returns. MCP name checks and the Windows MCP settings scan read the folder the agent uses.
- **Adding and removing.** Settings → Agents creates an empty folder under `agents` in Arco's data directory or takes over one that is already on this computer. Looking for those checks directory entries and file metadata, including the folders Kettu creates. Removing an agent leaves its folder in place. As with a harness's own agent, only add accounts whose sessions should be accessible to paired devices.
- **Antigravity's keychain entry.** `agy` keeps its Google sign-in in the system's keychain, which has room for one per user. Added agents run with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1` instead, which keeps the sign-in in a file in their own folder, so neither account can replace the other. The harness's own agent goes on using the keychain. Commands such as `agy login --status` and `agy usage` ignore the argument and look in the user's folder, so for an added agent they run with `HOME` and `USERPROFILE` set to the folder that holds its `.gemini`.
- **Program.** An added agent runs its harness's program unless it has its own `binaryPath`.
- **Signing in and out** runs in the harness's own program. Arco passes on the page, and the code that the user pastes. It never reads a token. After an account change it drops the usage limits, the saved options and any process prepared with the previous account. Claude Code and Pi run each conversation in a process that keeps the account it was started with, so Arco also ends their idle conversations, and the next message starts with the new account. Running ones finish first. Codex and ACP agents sign in inside the process that serves their conversations. After a sign-in in a terminal window their process starts again. See [accounts.rs](../crates/arco-core/src/service/accounts.rs).
- **Model services.** Pi can also use a gateway of the user's own, which needs an address and a key and no sign-in ([model_services.rs](../crates/arco-core/src/service/model_services.rs)). The settings hold its name, address and models. The key has a file of its own, [`service-keys.json`](../crates/arco-core/src/service_keys.rs), which no RPC method returns. [Pi's notes](agents/pi.md#model-services) say how Pi gets them.
- **Installing and updating.** Settings → Harness names the maker of each program and tells npm, winget, Homebrew and standalone copies apart, because each is updated by the tool that installed it ([harness.rs](../crates/arco-core/src/harness.rs)). A command runs only when the user asks for it. Installations run in a visible terminal window. An update first ends the idle conversations of every agent on that program. Newest versions are looked up on a click, or once when the page opens and the last answer is over six hours old.

| Harness | Sign in | Sign out |
|---|---|---|
| Codex | `account/login/start` on the app server | `account/logout` |
| Claude Code | `claude auth login` over pipes | `claude auth logout` |
| Pi | `pi auth login <provider>` in a terminal window, or a model service instead | `pi auth logout <provider>` |
| ACP agents | `authenticate`, or the agent's terminal command in a window | `logout` where the agent offers it |

### Codex: `codex app-server`

The native protocol of the Codex desktop app and IDE extension. Each active Codex home has its own app server. Arco starts additional servers on demand and closes them on agent release.

To opt into shared history under Codex's own agent, put a JSON array of absolute Codex home directories in `codex-homes.json` under the Arco data directory. Restart Arco after editing it. The list applies only when it includes the current home and no explicit `CODEX_HOME` is set in Arco's agent settings. All paired clients can access the combined catalog. Only include profiles that should share that access.

New sessions use the active home. The active home wins on duplicate IDs, followed by the remaining directories in list order. The index records which directory owns each entry for paging, search and usage. Before attaching, branching or editing history, Arco checks the thread ID against the native state tables. If a multi-profile lookup cannot confirm ownership, the operation fails without launching a session. The child receives its own `CODEX_HOME` and handles its own sign-in.

- `initialize` with `clientInfo { name: "arco", title: "Arco", version }`, then `initialized`.
- New thread: `thread/start` with `cwd` only. Model, reasoning effort, approval policy and sandbox are sent only when the user changed them. Never send `baseInstructions`, `developerInstructions`, dynamic tools or config overrides.
- Turn: `turn/start`; while running, a new message uses `turn/steer`; stop is `turn/interrupt`.
- Server requests (`item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`, `item/tool/requestUserInput`, `mcpServer/elicitation/request`) become `InteractionRequest` items.
- History: local inventory and native `thread/turns/list` and `thread/items/list`. When the server reports that the requested thread is unloaded or the paging method is unavailable, use `thread/read` with turns included. Continue with `thread/resume`.
- Options: `model/list` (models and their reasoning efforts), the collaboration/approval presets the server reports. Account: `account/read`, `account/login/*`, `account/rateLimits/read`.
- Mentions: `skills/list` fills the composer's `@` menu. A chosen skill is inserted as `$name` text, which Codex resolves itself; a name shared by several skills is inserted as `[$name](path)`. Mentioned files stay as paths in the text, because Codex's structured `mention` input selects skills, plugins and apps, not files.
- Everything in `~/.codex/config.toml` keeps working because Codex itself reads it: ChatGPT login, API keys, custom providers and gateways, hooks, MCP servers, skills. Arco has no provider logic.
- Generate the protocol types for the installed version with `codex app-server generate-json-schema` / `generate-ts` when in doubt; tolerate unknown fields and methods.

### Claude Code: `claude -p` with stream-json in both directions

This is the protocol the official Claude Agent SDK uses under the hood. One process per live thread.

- Start: `claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages` plus `--session-id <uuid>` (new) or `--resume <id>` (existing), in the thread's cwd. Permission prompts go to the host over the stdio control channel (verify the exact flag against the installed CLI and the SDK's own spawn code).
- Never pass `--system-prompt`, `--append-system-prompt`, `--mcp-config`, `--settings`, `--setting-sources`, `--tools`, `--allowedTools`, `--bare` or `--safe-mode`. With none of them the CLI uses its own Claude Code system prompt and loads user, project and local settings, so hooks, `CLAUDE.md`, skills, plugins and MCP servers behave as in the terminal.
- Control protocol: `initialize`, `can_use_tool` (permission requests, including `AskUserQuestion`), `interrupt`, `set_permission_mode`, `set_model`, and `apply_flag_settings` for the effort level and fast mode, sent only after the user changes them. Reference: the `@anthropic-ai/claude-agent-sdk` package (types in `sdk.d.ts`) and the open-source Python SDK.
- History: `~/.claude/projects/<encoded cwd>/<session>.jsonl`, read-only. Sidechain (sub-agent) records are shown under their `Task` tool call.

### Pi: `pi --mode rpc`

One process per conversation that is worked on. Stored conversations are read from Pi's session files, so listing, opening and searching them start nothing. Pi can also be reached over ACP through a community adapter, which runs this same mode behind another process. Arco talks to Pi directly, which starts sooner and takes about half the memory. See the [Pi notes](agents/pi.md).

### ACP agents: built-in presets & custom commands

One generic ACP v1 client (`agent-client-protocol` crate or a small hand-written JSON-RPC layer; pick whichever is lighter and more tolerant). One process per agent serves all of that agent's sessions, covering 19 built-in presets (`antigravity`, `devin`, `kiro`, `gemini`, `opencode`, `cursor`, `copilot`, `goose`, `cline`, `kimi`, `qwen-code`, `droid`, `amp`, `auggie`, `vibe`, `kilo`, `grok`, `deepseek`, `codebuddy`) and any user-configured stdio ACP command.

- `initialize` with `clientCapabilities { fs: { readTextFile: false, writeTextFile: false }, terminal: false }` so the agent uses its own tools and Arco adds nothing.
- `session/new` with `cwd` and `mcpServers: []`. Prompts are forwarded as typed: text, images, resource links for mentioned files.
- `session/update` notifications map to items; `session/request_permission` and elicitation become `InteractionRequest`s; `session/cancel` stops a turn.
- Kiro uses `_session/steer` for plain text during an active turn, including while a permission is pending. The user message appears when Kiro reports injection. Structured inputs wait for the next turn. Kiro V3 persistent consent uses the requested resource and workspace scope. An explicitly selected permission preset is applied on session creation or live attachment. History reads and option preparation use native defaults.
- Models, modes and thinking levels come from the agent's `configOptions` / `modes` and are changed with `session/set_config_option` / `session/set_mode`.
- History: `session/list` where advertised, `session/load` to read and continue.
- Auth: when the agent answers `auth_required`, the UI offers the agent's own `authMethods`; `authenticate` runs the agent's flow. A method of type `terminal` runs the agent's command in a visible window. Arco never sees a credential.
- Antigravity is launched exactly as Google documents for ACP clients: the unmodified `agy` binary with the single argument `acp`, signed in with its own cached login (or any other method the agent offers, such as a Gemini API key from the environment). On the first options request with no usable cached catalog, Arco asks ACP for an unsent, reusable session and reads its native model, thought-level and mode choices. Subsequent lookups use the versioned catalog. This does not send a prompt or apply any choice to an existing conversation. See `docs/agents/antigravity.md` for the policy background.
- Devin is launched as `devin acp --process-model in-process`.

## Sessions

- A thread id is `<agentId>:<nativeSessionId>`. Threads exist whether or not Arco started them; attaching a live native session to one makes it `live`.
- Each open thread keeps its items in memory and an event log with a per-thread `seq`. Clients open a thread, get the newest page of items plus the current `seq`, then receive `thread.event`s. After a reconnect the client opens the thread again and replaces its copy.
- Sending to a thread that is not live resumes the native session first (`thread/resume`, `--resume`, `session/load` or `session/resume`). If the agent cannot resume it, the thread is read-only (`resumable: false`).
- The dormant history cache has a 90-second idle limit, a count limit and a byte budget. Message storage and terminal buffers count by allocated capacity. Active or observed threads and unread results stay protected. These rules are separate from live process release. A fork shares the source message vector until a writer needs an independent copy. See [session maintenance](../crates/arco-core/src/sessions.rs).
- The `idleReleaseMinutes` setting controls live sessions with no running turn, open request, queued message, side question, or post-prompt descendant still running. The same work makes quitting or installing an update ask first. On multiplexed runtimes, descendant protection applies to all attached sessions. Runtime helpers that appear late can also hold the process open. Later calls restart released runtimes on demand. Dormant protocol history polls slow down to about once a minute. File changes and open history threads still trigger timely refreshes.
- Windows uses a Job Object with `KILL_ON_JOB_CLOSE` for each owned process tree. On Unix a watchdog in the original process group detects stop, drop, and loss of the core, including a hard kill. It kills the original group. On Linux (`/proc`) and macOS (`libproc`) it also checks the descendant tree every 50 ms and at shutdown, and kills recorded descendants that moved to other groups or sessions after checking PID and start time. This covers up to 8,192 tracked processes per tree. A process that leaves the group and is reparented between snapshots can escape Unix tracking. Browsers launched through the system sign-in flow outside the owned process tree remain under system control.

The BTW panel sends a question over its own connection-scoped handle. Codex uses the parent session's existing app-server and provider. Its ephemeral thread stays outside the core's session registry and has its own event reader. The reader returns text and declines host interactions on the child. It answers an inherited dynamic tool call with a failed result and keeps the chat. It also ignores Codex's own resource and template listing notifications. Other MCP calls, commands, file changes, multi-agent calls, web searches and image generation end the chat. Closing the side chat interrupts only its child turn and unsubscribes the child with zero native unload delay. A delayed allocation response still releases the temporary thread. Claude Code uses the live session's native `side_question` control, with a request-specific cancellation and a bounded copy of earlier side exchanges.

At each Codex side send, the core takes a bounded pass over the newest main items. The initial fork inherits native history. Arco tracks the reference cursor by item ordinal and checks the prefixes of changing text, so an in-progress answer can contribute its new suffix or completion after the next explicit question. The reference can include tool status without tool output. There is no background context copy or model traffic between questions. The desktop context preview reads already loaded rows on demand. A closed panel keeps a limited in-memory text transcript and drops its Markdown rendering state.

## History (read-only)

When clients request deferred output, the core skips copying completed terminal payloads larger than 8 KiB into response pages. A full-output request bypasses reduced pages. Codex projection reads can skip decoding the large string when its JSON representation proves that the decoded value exceeds the threshold. Ambiguous escapes and unfinished commands use the regular decoder.

The [Codex projection cache](../crates/arco-core/src/history/native/codex/cache.rs) belongs to one core. It holds up to eight reduced pages (2 MiB combined budget) and one searchable thread (8 MiB budget). Five seconds of inactivity invalidate reuse. Each lookup checks the database path and version. WAL readers compare the data version on the same connection. Closed databases use file metadata and the SQLite header, and their immutable connections are never retained. A second search can prepare a case-folded text buffer in the background. Oversized threads still scan the original rows. All of this state is transient and never changes an agent's database.

The history readers produce `ThreadSummary` rows for the index and items on demand:

| Agent | Listing | Items | Continue |
|---|---|---|---|
| Codex | Native state DB, archived and active rollouts, stored history projections, and cached Desktop catalogs. `thread/list` on installations without a readable state DB. | Paged native turns and items, with a read-only projection or rollout fallback, including compressed segments. Catalog-only sessions have titles and no local body. | `thread/resume` for local sessions |
| Claude Code | scan `~/.claude/projects/**/*.jsonl` | parse the JSONL | `--resume <id>` |
| Pi | Session files under the agent folder's `sessions` | parse the JSONL along the newest branch | `pi --mode rpc --session <file>` |
| Antigravity (CLI/ACP store) | ACP `session/list` | ACP `session/load` | same session |
| Antigravity (desktop app store) | `~/.gemini/antigravity/conversation_summaries.db` | `conversations/<id>.db` (`steps` protobuf, decoded best-effort; text from the FTS tables) | read-only unless ACP can load it |
| DeepSeek Harness | ACP inventory plus read-only V4 logs from the DSH session store. Archive state comes from the local DSH workspace registry and is overridden by explicit Arco choices. | V4 JSONL or Zstandard session logs, with ACP replay where supported. | ACP session/resume |
| Devin | Read-only local SQLite inventory on Windows where available, otherwise ACP `session/list` | Read the saved main chain from SQLite when available, otherwise ACP `session/load`. | same session via ACP |
| Kiro and custom ACP | ACP `session/list` | ACP `session/load`. Kiro's native JSONL can supply verified turn boundaries and elapsed time for matching replayed prompts. | native ACP capabilities |

Foreign SQLite readers take no write or exclusive locks and create no files. A WAL database is read with `mode=ro`, using a shared read mark for the duration of one short batch in the Antigravity store. An unavailable WAL is retried on a subsequent scan. A database without a WAL can be opened with `immutable=1`. Arco can rebuild the search index from the available stores. A file watcher keeps threads that are being written by other apps fresh. Watching must not keep files locked on Windows.

Goose, Dario and other ACP agents without readable files have to start and replay a conversation before it can be shown, which takes seconds. The core therefore [keeps the last replay](../crates/arco-core/src/history/kept.rs), compressed, and opens the conversation from that copy. The agent then replays it in the background. Messages added since arrive as ordinary events, and a history that was rewritten makes clients reopen the thread. Sending, changing options and everything else that acts on the conversation waits for the agent's answer. Reading, paging and searching do not. Removing a conversation removes its copy.

The core opens the current index before serving requests. It creates the schema without scanning or repairing a previous generation. Background workers compare native source marks with successfully indexed marks, so interrupted work resumes on the next scan. One transaction writes a thread's message text and item targets without copying the source fingerprint to each item. It rewrites only the items whose text changed, appeared or went away, and replaces the whole thread when more than half of them change. While a session keeps growing, digests kept from the previous write stand in for rereading its stored text. Claude metadata, and the transcript of a session read again within ten minutes, are parsed from where the previous read stopped while the file has only been appended to. Token usage from a Codex rollout works the same way. The Codex state table holds whole first messages in three columns. A scan compares those by length and the other columns by value, and reads a row in full only after a change ([resume.rs](../crates/arco-core/src/history/native/codex/resume.rs)). Summaries keep at most 512 characters of a title and 2,048 of a preview. The index still holds the full first message as message text. Debounced file notifications and polling cover file changes, protocol sources and missed events. Some agents report a session as updated because Arco loaded it. When a repeated load brings the same messages, an update time within that load does not cause another.

Codex can discover sessions under multiple configured roots. [Native lookup](../crates/arco-core/src/history/native/codex.rs) associates a session with its source directory so that resuming it uses the original account. Devin's local snapshot supports browsing and indexing while another process holds the native session or before ACP sign-in. Resuming still requires ACP sign-in and the native session lock.

`ThreadSource` generally comes from the agent's own records. The core remembers sessions created or forked in Arco in `~/.arco/state.json`. These retain `ThreadSource::Arco` even when another entry point appears in the native record. Arco uses native evidence of non-interactive or child sessions to classify internal activity. Prompt text alone cannot determine that classification.

`updatedAt` is the newest event timestamp recorded in the native session, not the file's modification time. Agents append untimestamped metadata (titles, tool lists, lineage) long after the conversation, so mtime is only a fallback when a record carries no timestamps.

Historical `TurnEnd` items carry completion metadata supported by the source. A generic ACP replay can infer a boundary when a settled answer is followed by the next user input. Native completion events can also close the final turn. Timestamps, elapsed time and token usage are optional.

## Search

The [search index](../crates/arco-core/src/storage.rs) keeps title and message hits separate while ranking threads. The dedicated reader can reuse up to eight small result sets for 15 seconds. A change in SQLite data version or thread overlays invalidates the cache. Scope and limit must match, and each lookup checks project visibility. Filtered pages are never cached.

The [file finder](../crates/arco-core/src/files/search.rs) reuses paths for one validated project, with a 24 MiB retention budget and a 100,000-entry visit limit. Windows and macOS watch for structural and ignore-file changes and expire the list after ten seconds. Without a watcher the lifetime is 750 ms. Oversized projects still produce a bounded set of matches without retaining the index. Remote clients must pass the workspace check on every request.

## Read-only Git queries

The Windows conversation footer opens a local branch overview on demand. It counts distinct changed paths without computing line counts, compares the current tip with the locally recorded upstream and reads the worktree's `FETCH_HEAD` timestamp. It never fetches. Branch tips and the first 100 outgoing commit subjects load only when selected. Selecting a branch opens its commit without checking it out.

The popover uses the existing desktop runtime. Dismissal or loss of the trigger cancels its tasks and releases list data. One conversation and branch can reuse a local summary for four seconds and a review lookup for one minute. Expiry is checked on open without polling. GitHub.com and GitLab.com lookups use the installed `gh` or `glab` only when requested. An explicit refresh also refreshes a previously requested review. Remote desktop clients retain the server-backed history and changes menu.

Repository discovery, status, line counts, working tree diffs, review, history, blame, branches and worktree listing run on blocking workers using gitoxide (`gix`). Only creating a worktree and resolving its creation parameters still require the Git executable. The native folder browser requests status when a file needs repository context or a Git view opens. The Windows watcher coalesces changes during a read into one trailing refresh. Concurrent status callers for the same root share an in-flight computation. Completed results are discarded, while a bounded cache retains line counts by the converted content of both sides and the diff algorithm.

A repository is discovered from the workspace and opened with its own and the user's configuration only: no system configuration (finding it on Windows runs `git`), no include files and no `GIT_*` environment overrides. The one exception is `core.autocrlf`, which Git for Windows sets system-wide: when neither the repository nor the user sets it, the system gitconfig file is read directly once per process (`/etc/gitconfig`, or `etc/gitconfig` beside Git for Windows), honouring `GIT_CONFIG_NOSYSTEM` and `GIT_CONFIG_SYSTEM`. Blame converts line endings with gitoxide's built-in pipeline and the `text`, `eol` and `binary` attributes, taking a `.gitattributes` missing from the work tree from the index as Git does; it reads the index once per index version and file, keeping only the `.gitattributes` entries on the file's path and the file's staged blob; filter drivers, text conversion and other configured commands are never run, objects are never fetched, and nothing is written. Remote clients reach only work trees inside known projects, and file paths are checked like `workspace.gitDiff`.

Repository history walks once per repository and scope in date order with children first, using the commit-graph file when present (a shallow clone walks by commit time instead). The History list and the Graph page through the same kept rows. Graph lanes are laid out in the core as rows arrive. The lanes keep a map from awaited commit to lane and a set of free lanes, so placing a commit costs its parents' lookups rather than a scan of every lane. Every 256 rows the core keeps only the awaited commits and the next colour, and rebuilds the map and free set when it restores one, so any row window is drawn by replaying at most 256 rows. A page carries only the line segments that cross the requested lane window (at most 64 lanes), so a page of a graph with hundreds of branches stays as small as one with a few; the client shows the lanes that fit beside the titles, marks nodes outside them with an arrow at the edge, and moves the window with buttons, a sideways scroll or by selecting a commit. File history follows renames and Git's default merge simplification, scanning a bounded number of commits per request and resuming on the next. Blame starts from the work tree bytes, converted to what `git add` would store, and HEAD, so uncommitted lines have no commit, and caches 512-line blocks. It also returns the preview snapshot of the bytes it read, and the client pauses attributions when that differs from the text on screen. Both follow renames the way `git log --follow` does: only where a commit adds the followed file, and comparing it only with the files that commit deleted, so a commit that moves many files costs one comparison per deleted file. Commit details detect renames among all changed files, comparing contents only while added times deleted files stay under 10,000. Walks are replaced when HEAD or any ref moves, blame when HEAD or the file's bytes change, and unused walks are dropped after 30 seconds so their mapped pack and commit-graph files are released.

## Background work

An agent's tools can leave processes running after its turn ends (background shells, delegated agents). Each runtime records its existing child processes before the first user prompt. Live descendants that appear after that snapshot count as possible background work across turns and sessions on that runtime. Idle release waits for them because releasing the agent process ends its tree. `threads.detach` refuses with `background_work` until the client confirms with `force`. So do rolling back and permanently deleting a conversation, which need its session closed. For these two the helpers that belong to the agent's CLI and end with it do not count, so the user is asked only about work such as a development server or an MCP server. Every release is logged with its reason. Arco never prompts the agent when background work finishes; whether the agent resumes on its own is native behaviour.

## Links between agents

When an agent starts a delegated session, the child runtime stores it separately. The linker looks for the parent tool call using the following evidence.

1. **Exact**. The agent's store names the parent, or the launch returned the child's session ID. A later read of the same background shell handle can supply this output for the launch.
2. **Prompt**: the child's first user message is contained in the parent's command line or in a file that command read from stdin.
3. **Heuristic**. Arco compares the working directory and start of a non-interactive session with the parent's commands. Unidentified commands qualify while running, in the background, or after at least 10 seconds of execution. Within a 60-second launch window, explicit script output or task filenames in the child's prompt help disambiguate overlapping jobs. Executable start times from the runtime's own descendants can corroborate a unique candidate. They never break a tie because sessions can share a runtime. No script is executed for discovery. The launch window never determines task completion.

A link sets `ThreadSummary.parent` on the child and adds the child to `ToolCall.childThreadIds` on the parent's tool call. Links are recomputed incrementally as either side changes, so a running child shows up under the running tool call and streams as its file grows.

Matching prefers exact evidence, then prompts, then matching directories and execution windows. Known timestamps rule out a child that started before the parent call. Ambiguous matches at the strongest tier stay unlinked unless the native store identifies a parent. Native sub-agent sessions appear under their parents when that relationship is available. Inline sidechains remain timeline items.

`arco threads` lists indexed roots, including archived roots. `arco threads --children-of <id>` lists children. `arco threads --search <phrase>` searches titles and messages. `arco links` lists the tier and both thread IDs and titles.

## Workflows

Opening the workflow view loads templates and a page of 20 runs. Ordinary chat startup needs neither request. A live step registers its own waiter and reads confirmed turn ends from its session timeline from the delivery cursor. The workflow never consumes the shared UI event queue. Only a normal turn end can advance a step. An ambiguous review, missing target or conflicting verdict requires a human decision.

The core serializes state changes on the blocking pool and atomically saves each run before dispatching work. A stop cancels outstanding waiters, including starts that have yet to return their session ID. Resuming a rejected send preserves its original instructions. An uncertain delivery is never automatically replayed. Two reviews targeting the same session must wait for all outstanding revisions.

A [workflow](../crates/arco-core/src/workflows.rs) runs agent and human steps from a saved template. Each agent step is one session, started and written to through the same paths as `threads.start`, `threads.send` and `threads.interrupt`. Later rounds of a step continue its session. Every message the workflow writes starts with a label naming the workflow and step, and the user's own messages to a step session are sent unchanged.

A step starts when every step leading to it is done, so a merge after parallel steps starts once. A step with send-back targets is a review: its last answer must end with an `arco-review` JSON block giving pass or fail and the step each comment is for. A failing review sends back only the steps its comments name; the steps between them and the review run again before the review does. Each review has a send-back limit that the user can change during the run. When it is used up, an unreadable verdict appears, a session fails or stops without finishing a turn, or the user stops a step, the step waits for the user with a stated remedy. Nothing is resent on its own.

The run file `workflows/runs/<id>.json` in Arco's data directory is the source of truth and is replaced atomically after each change. On restart, steps that were running wait for the user. Step sessions record their run in their Arco overlay (`state.json`), because index links are recomputed; lists treat `workflow:<run id>` as their parent, so they stay out of the root list and appear under the run. Archiving a run archives its step sessions in Arco's state only. Parallel agent steps can run in detached worktrees that the user approves when starting; Arco never merges or removes them.

## Server and remote access

- The server binds `127.0.0.1`. The desktop client can explicitly enable remote access and start Tailscale Serve on HTTPS port `8443` for the machine's Tailscale DNS name. Arco runs a process-scoped Serve entry in the background. Disabling remote access or exiting removes that entry. If the Serve process exits, Core clears its address and pending pairing code, disconnects its clients, and publishes the new status. Arco refuses to take an occupied port `8443`.
- The host can instead explicitly allow one HTTPS origin served by an independently managed reverse proxy. The proxy forwards HTTP and WebSocket to the same loopback Core instance. A headless host can declare the origin with `arco serve --port … --remote-url …`. See [remote access](remote.md).
- LAN access binds a second listener on the private IPv4 address of the interface that carries the default route (same port when free), serving the same app over plain HTTP. Requests on it are classified by the listener, never by `Host`: they must name that exact address, accept only an `http` origin, never reach local token exchange, and use the TCP peer for pairing limits (`X-Forwarded-For` is ignored). Stopping LAN access closes the listener and its sockets.
- With `remoteResume` on, the server restarts the method kept in `state.json` (`remote`, cleared when the user stops remote access) at launch, retrying for about a minute while Tailscale or the network comes up; the last failure is reported as `resumeError`.
- All HTTP routes and WebSocket upgrades check `Host` and any supplied `Origin`. The active remote authority must match the configured proxy or Arco's active Serve entry. Only the loopback origin supports local token exchange. Stopping remote access or switching its origin clears the pairing code and disconnects sockets on the old origin.
- The embedded desktop connector uses a process-local session. Network clients on loopback exchange their bootstrap token for a local session token. Remote devices exchange a single-use, 10-minute code for a paired session token. Global and per-peer budgets apply to each pairing code. The core stores session hashes and validates the supplied token in `app.hello` or the HTTP bearer header. WebSockets must authenticate within four seconds. Disabling remote access or revoking a device closes its remote sockets. The local client can revoke its issued session tokens through `remote.revokeDevice` with device ID `local`.
- HTTP endpoints: `GET /api/health`, `POST /api/auth/local`, `POST /api/auth/pair`, `GET /api/ws`, and the static UI with SPA fallback. Everything else goes over the WebSocket (see `docs/API.md`).
- The core embeds the browser client from `apps/web/dist` at build time. In development `ARCO_WEB_DIR` serves it from disk, and the Vite dev server proxies `/api` to the core.

## Verifiable cleanliness

1. **Raw view.** `threads.raw` returns the wire log, including the command line and the names of environment overrides used to start the agent. Environment override values are masked.
2. **Footprint test.** An integration test runs full sessions against fake agents with `HOME`/`USERPROFILE` pointed at a temp directory, snapshots the tree before and after, and fails on any change outside `.arco` that the fake agent did not make itself.
3. **No-injection test.** For every adapter, a test sends a prompt through a fake agent and asserts that the user text arrives byte-for-byte and that no system prompt, instruction, tool or MCP field is present in any outgoing message.
4. **Orphan test.** Start agents, kill the core hard, assert no child survives.

## Original implementation milestones

- **M0** core skeleton, three adapters, `arco probe <agent>` (new session, one prompt, streaming, one permission round-trip, resume by id) with wire logs.
- **M1** server + UI + desktop shell on Windows: new and continued threads for all four agents.
- **M2** history for all four agents, filters, full-text search.
- **M3** links between agents, live child sessions.
- **M4** remote access: pairing, `tailscale serve`, phone layout, reconnect.
- **M5** macOS and Linux builds, installers, `arco serve`, docs.
