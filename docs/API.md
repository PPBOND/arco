# UI protocol

Types are defined in `crates/arco-proto` and generated for TypeScript into `apps/web/src/api/bindings` (`cargo test -p arco-proto`). This file is the method catalogue.

## Transport

The Windows desktop normally uses [DesktopConnector](../crates/arco-core/src/server.rs). It creates a process-local session and exchanges RPC messages with the core through in-memory channels. The client still sends `app.hello` and uses the same request IDs, events and authorization checks as the network transport.

Browsers, clients attached to an external core and the Windows diagnostic WebSocket mode use these HTTP endpoints.

- `GET /api/health` -> `{ "ok": true, "version": "..." }` (no auth).
- `POST /api/auth/local` `{ "token": "..." }` -> `AuthSession`. Loopback clients exchange the launch token from the URL fragment (`/#token=...`) for a session. The browser removes the fragment from its address bar.
- `POST /api/auth/pair` `{ "code": "...", "deviceName": "...", "proposedSession": "..." }` -> `AuthSession` for a new or recovered device. `proposedSession` is optional. Clients that supply it must use cryptographically random 16-byte and 32-byte values for the ID and secret, respectively, written as lowercase hexadecimal and separated by a dot. Keep it private like any session credential. Clients that omit it receive a server-generated session.
- `GET /api/auth/session` with `Authorization: Bearer <session>` -> `200 { "authenticated": true, "remoteClient": bool }` or `401`.
- `GET /api/ws` -> WebSocket, JSON text frames:
  - request `{ "id": 1, "method": "threads.list", "params": { ... } }`
  - response `{ "id": 1, "result": { ... } }` or `{ "id": 1, "error": { "code": "not_found", "message": "..." } }`
  - event `{ "event": "thread.event", "data": { ... } }`

**No cookies.** The client presents its `session` string in `app.hello` on the WebSocket and as a bearer token on HTTP. Local browser sessions use `sessionStorage`. When the user keeps **Remember this browser** selected during HTTPS pairing, the web client uses origin-scoped `localStorage` so a new tab can reconnect. A temporary pairing uses `sessionStorage`. Both modes can fall back to memory if browser storage is unavailable. The client drops a rejected credential after HTTP `401`. A WebSocket must complete a valid `app.hello` within a few seconds, and every other method is refused until then. `Origin` and `Host` are still checked on every request and upgrade.

The web client gives each authentication request 15 seconds, including reading the response body. The local retry action keeps the launch token available across temporary errors. The pairing form keeps the code, device name and proposed session after a timeout. The first successful pairing consumes the code. Repeating the same proposal can recover that device while its session is valid, and a different proposal still needs a valid unused code. The host persists the device ID and a hash of its secret.

After `app.hello`, requests can complete out of order while events continue to arrive. Match responses by `id`. If the server sends `{"event":"app.resync","data":{}}`, reload lists and reopen open threads.

Supply a unique `clientMessageId` on `threads.start` and `threads.send`. IDs are scoped to the originating device and, for `threads.send`, to the thread. After a lost response, repeat the request with the original ID and `recoverOnly: true` to check the result. A confirmed start returns the original thread. A confirmed send returns the original acknowledgement. The host retains up to 256 start attempts and 256 accepted sends per retained thread in memory. If a receipt is missing, including after a host restart, recovery returns `delivery_unknown` without creating a session or submitting a message. Check the thread history before sending again. Use a fresh ID for each new message, including repeated text.

Unknown fields must be ignored by both sides. Timestamps are milliseconds since the Unix epoch.

Clients may pass `deferTerminalOutput: true` to `threads.open` and `threads.items`. Finished terminal blocks with large output then carry `outputDeferred: true` and an empty `output` field. To load the full block, fetch one item before its ordinal plus one with `threads.items`, omit `deferTerminalOutput`, and confirm that the returned item has the requested ID and ordinal.

## Methods

| Method | Params | Result | Notes |
|---|---|---|---|
| `app.hello` | `HelloParams` | `AppInfo` | First call on every connection. |
| `app.ping` | `Empty` | `Empty` | Checks that an authenticated connection can still receive replies. |
| `agents.list` | `Empty` | `AgentsResult` | Cached detection. |
| `agents.refresh` | `Empty` | `AgentsResult` | Re-detect binaries, versions and auth state, and refresh official rate limits where available. |
| `agents.authenticate` | `AuthenticateParams` | `AuthenticateResult` | Runs the agent's own sign-in method. A result with a URL or code requires a follow-up step. The local client checks the agent's sign-in status when the window regains focus. |
| `agents.warmCodex` | `Empty` | `Empty` | Starts or reuses the Codex app-server during local draft editing. The request carries no draft content and creates no thread or turn. |
| `agents.mentions` | `AgentMentionsParams` | `AgentMentionsResult` | Entries of the agent's own catalogue for the composer's `@` menu, such as Codex skills, when `capabilities.mentionTargets` is true. Each carries the text to insert, written in the agent's own syntax. The list is what the agent offers in that folder, including its user-level entries. Remote clients are limited to known project roots. |
| `agents.options` | `AgentOptionsParams` | `AgentOptionsResult` | Options and slash commands for a new thread, from Arco's versioned cache of the native options. A response with `needsSession: true` may contain partial options. An explicit `prepare: true` refreshes the options and may prepare the session that the next start will use. |
| `projects.list` | `Empty` | `ProjectsResult` | Includes hidden projects. Missing directories sort last. |
| `projects.add` | `ProjectAddParams` | `Project` | Desktop client only. Adds a folder to Arco's list. |
| `projects.remove` | `ProjectAddParams` | `Empty` | Desktop client only. Removes a manually added folder. Projects discovered from sessions can only be hidden. |
| `projects.update` | `ProjectUpdateParams` | `Project` | Arco-local name, pin, hide. |
| `threads.list` | `ThreadsListParams` | `ThreadsListResult` | Newest first, paged. Linked children appear when `includeChildren` is true or `parentId` is supplied. Automated/internal sessions (`internal: true`) are omitted unless `includeInternal` is true. |
| `threads.active` | `{}` | `ThreadsListResult` | Running root threads, roots awaiting input, and attached roots with an unreviewed failure, independent of history filters and pagination. |
| `threads.lookup` | `ThreadLookupParams` | `ThreadsListResult` | Desktop only. Looks up up to 128 indexed IDs without opening the sessions. Deleted and unavailable records are omitted. |
| `threads.open` | `ThreadOpenParams` | `ThreadOpenResult` | Loads items and subscribes to `thread.event`. A detached thread also gets its cached options, commands and saved choices. |
| `threads.close` | `ThreadIdParams` | `Empty` | Unsubscribes. Does not stop the agent. |
| `threads.items` | `ThreadItemsParams` | `ThreadItemsResult` | Fetches an older page. Pass `snapshotSeq` from the open result that supplied the ordinal. A `history_changed` error means the client must reopen before paging again. |
| `threads.find` | `ThreadFindParams` | `ThreadFindResult` | Literal, case-insensitive find over the user and agent messages of one thread, including history the client has not loaded yet. Returns the matching item IDs and ordinals, oldest first, with an occurrence count each. |
| `threads.start` | `ThreadStartParams` | `ThreadResult` | Creates the native session, sends the first message, subscribes. |
| `threads.fork` | `ThreadForkParams` | `ThreadResult` | Forks an idle native session and subscribes to the new one. The new session reports its own effective options. A checkpoint requires native support. |
| `threads.send` | `ThreadSendParams` | `Empty` | Resumes the native session if needed. During a running turn: steers when the agent supports it, otherwise queues. A queued message that fails to send, or a queue left when the agent exits, stays queued until the next send, which sends it first. |
| `threads.editQueued` | `ThreadQueueCancelParams` | `Empty` | Removes a waiting message so the client can restore it to its draft. Returns `not_found` if the entry has left the queue and `busy` if it is being steered. |
| `threads.interrupt` | `ThreadIdParams` | `Empty` | |
| `threads.setOption` | `ThreadSetOptionParams` | `OptionsResult` | Model, mode, thinking level, ... |
| `threads.respond` | `ThreadRespondParams` | `Empty` | Answers a permission request or question. |
| `projects.archiveThreads` | `ProjectAddParams` | `ProjectArchiveResult` | Archives inactive, unpinned root threads in the specified project in one Arco-local state update. |
| `threads.update` | `ThreadUpdateParams` | `ThreadResult` | Arco-local title, archive and pin flags. Never modifies the agent's own store. |
| `threads.setDeleted` | `ThreadSetDeletedParams` | `Empty` | Deletes or restores a conversation in Arco's lists and search while preserving its records and files. A confirmed local request with `deleted: true, purge: true` uses the agent's native deletion capability and clears Arco's per-conversation wire log and index. Workspace files are retained. |
| `threads.acknowledgeFailure` | `ThreadAcknowledgeFailureParams` | `ThreadResult` | Clears the reminder if the supplied failure ID still matches the thread. The runtime status and conversation are preserved. |
| `threads.detach` | `ThreadDetachParams` | `Empty` | Detaches this native session and releases its runtime once no other live session or agent operation needs it. Fails with `background_work` while the runtime has live descendants that appeared after it began processing prompts, unless `force` is `true`. |
| `threads.rollback` | `ThreadRollbackParams` | `ThreadOpenResult` | Requires a resumable, idle thread with `historyEdit.rollbackConversation` support and the last user message ID visible when confirming the edit. Excludes the specified native turn and all later turns from the conversation. Returns a fresh snapshot and subscribes the caller. Other views refresh on `app.resync`. |
| `threads.sideQuestion` | `ThreadSideQuestionParams` | `ThreadSideQuestionResult` | Sends one question through the native side-question capability and returns its answer outside the main thread. Requires a resumable thread and `sideQuestion` support. |
| `threads.rewindFiles` | `ThreadRewindFilesParams` | `RewindFilesResult` | Requires a resumable, idle thread and a native user-message checkpoint UUID. `dryRun: true` previews the changes. Applying restores tracked files through the agent; `skippedLinks` counts files it left alone because a link made restoring them unsafe (always 0 in a preview). Check `historyEdit.rewindFiles` and `historyEdit.previewRewindFiles` for support. |
| `threads.raw` | `ThreadRawParams` | `ThreadRawResult` | Per-thread wire log. Send the last response's live `cursor` for an incremental page. Append entries when `append` is true, otherwise replace the buffer. Full pages report the preserved launch and handshake count as `prefixLen`. |
| `search.threads` | `SearchParams` | `SearchResult` | Case-insensitive full-text search over titles and user and agent messages. Every space-separated term must match from the start of a word; quoted text matches as an exact phrase. Chinese and Japanese text matches as substrings. Returns one hit per thread, ranked by relevance with title matches and recent threads weighted up and archived threads weighted down, with a matching snippet and, when a message matched, its `itemId`. Automated sessions are left out unless `includeInternal`, and threads of hidden projects unless `includeHidden`. Snippet text is HTML-escaped and matches use `<mark>` tags. |
| `fs.list` | `FsListParams` | `FsListResult` | Read-only folder picker. Remote clients are limited to known project roots. |
| `fs.find` | `FsFindParams` | `FsFindResult` | File-name matches rank first. Set `filesOnly` to return only regular files. Git ignore rules apply and hidden entries are included inside Git repositories. The walk skips `.git` and visits up to 100,000 entries. Remote clients are limited to known project roots. |
| `workspace.gitStatus` | `WorkspacePathParams` | `GitStatusResult` | Read-only Git branch and changed-file summary (`--no-optional-locks`). A staged deletion followed by an untracked file at the same path is a single `replaced` entry. Remote clients are limited to known project roots. |
| `workspace.gitDiff` | `GitDiffParams` | `GitDiffResult` | Read-only Git diff for one changed file. Remote clients are limited to known project roots. |
| `workspace.gitReview` | `GitReviewParams` | `GitReviewResult` | Compares HEAD with the working tree and returns the displayed snapshot, old and new line numbers, and saved notes. If `knownSnapshot` matches, retain the cached rows and gaps and use the returned notes. Pass the rename's `oldPath` from Git status. The patch is capped at 256 KiB and 12,000 rows. Remote clients are limited to known worktrees. |
| `workspace.gitReviewContext` | `GitReviewContextParams` | `GitReviewRow[]` | Returns up to 100 unchanged rows from one gap in a Git review snapshot. Supply both line offsets. Context scans up to 8 MiB per side and returns up to 256 KiB of row text. A changed snapshot or mismatched text rejects the request. |
| `workspace.gitLog` | `GitLogParams` | `GitLogResult` | Read-only commit history computed in the core without the git binary. Without `path`, returns repository history in `git log --date-order` order (no parent before its children) from HEAD, or with `scope: all` also from local and remote branches and tags, with one graph row per commit: the node's lane and colour, the graph's width, and the line segments in that row that cross lanes `laneStart` to `laneStart + laneCount` (default 0 and 32, at most 64 lanes). A node outside those lanes still reports its lane, so clients can point at it and move the window. With `path`, returns the file's history from HEAD like `git log --follow`, with each commit's older path when it was renamed. Rows `start` to `start + count` (at most 500) come from one walk kept per repository, so later pages and earlier windows are not walked again. A request adds a bounded number of rows; while `complete` is false, ask again for rows past `loaded`. A new `snapshot` means HEAD or a ref moved: drop rows loaded under the old one. Walks keep up to 250,000 rows and are released after 30 seconds unused. Remote clients are limited to known project roots. |
| `workspace.gitCommit` | `GitCommitParams` | `GitCommitResult` | Read-only details of one commit: message, author, committer, refs, and the files changed from its first parent (or an empty tree for a root commit) with renames and line counts. `id` may be a full or abbreviated id (at least 4 digits) or a reference name such as `main`, `v1.0` or `origin/main`; the result carries the full id. Lists up to 3,000 files; counts lines for the first 1,000 non-binary files within 64 MiB. Remote clients are limited to known project roots. |
| `workspace.gitCommitDiff` | `GitCommitDiffParams` | `GitCommitDiffResult` | Read-only line changes of one file in a commit, from its first parent (or nothing for a root commit), as unified diff rows with 3 lines of context, using the repository's diff algorithm. Pass `oldPath` for a renamed file; without it, a file missing from the parent is matched to a rename the way `workspace.gitCommit` finds them, and the result names it. Binary files and submodules return `binary`; files over 16 MiB return `truncated` without rows, and rows stop at 12,000. `notes` are the review notes saved on this file in this commit. Remote clients are limited to known project roots. |
| `workspace.gitBlame` | `GitBlameParams` | `GitBlameResult` | Read-only blame of the work tree file for up to 2,000 lines, starting from HEAD and following renames. Lines changed in the work tree have no `commit`. The work tree bytes are converted the way `git add` would, following `core.autocrlf`, `core.eol` and the `text`, `eol` and `binary` attributes (from the work tree, or from the index where a `.gitattributes` is missing there), without running filter drivers. Results are cached by 512-line block under `snapshot`, which changes with HEAD or the converted bytes. `fileSnapshot` is the `review.snapshot` that `workspace.readFile` returns for the same bytes; when it differs from the preview's, the file changed in between and the client should reload both before showing attributions. Regular non-binary files up to 16 MiB inside the work tree only. Remote clients are limited to known project roots. A client that blames before the user asks sets `prefetch: true`; the core then runs the request below normal thread priority. |
| `workspace.listFiles` | `WorkspaceFileParams` | `FsEntry[]` | Returns one directory level. Use an empty `path` for the workspace root. Entry paths are relative to `cwd`. Remote clients are limited to known project roots. |
| `workspace.readFile` | `WorkspaceFileParams` | `WorkspaceFileResult` | Read-only preview of a regular file. UTF-8 source, including SVG, is capped at 256 KiB. A text preview includes its snapshot, last complete reviewable line, and saved notes. Raster images are capped at 4 MiB. Remote clients use a known workspace and relative paths. On desktop, an empty `cwd` allows an absolute or `~`-expanded path. The deepest known project containing the file supplies its review scope when no workspace is supplied. |
| `workspace.saveReview` | `ReviewSaveParams` | `ReviewNote` | Saves a note for an inclusive 1-based range in the supplied snapshot. Use `source` for text or Markdown and `old` or `new` for one side of a Git hunk. For a hunk of a commit's changes, pass the commit's full id as both `commit` and `snapshot`. Supply a 32-character hexadecimal ID and up to 4,096 UTF-8 bytes of text. Repeating an identical write to the same snapshot returns the existing note. Each file view has a 200-note limit. |
| `workspace.inlineImage` | `WorkspaceFileParams` | `FilePreviewContent` | Desktop-only raster preview with the same signature checks and 4 MiB limit as file preview. Uses an absolute workspace and relative file path. It skips filesystem links and requires a fixed or RAM drive on Windows. |
| `workspace.worktrees` | `WorkspacePathParams` | `WorktreesResult` | Read-only list of registered Git worktrees. Remote clients are limited to known project roots for the requested checkout. |
| `workspace.gitBranches` | `WorkspacePathParams` | `GitBranchesResult` | Read-only list of local branches, most recently committed first, to start a new worktree from. `current` is the branch checked out at `cwd` and is absent on a detached HEAD. Outside a Git work tree `isRepo` is false. Remote clients are limited to known project roots. |
| `workspace.createWorktree` | `CreateWorktreeParams` | `CreateWorktreeResult` | Desktop client only. Runs `git worktree add --detach` for the repository at `cwd`, in `<Arco data directory>/worktrees/<4 hexadecimal digits>/<main checkout's folder name>`, at the tip of `base` (a local branch first, otherwise any commit Git can resolve) or at the commit checked out at `cwd`. No branch is created, and uncommitted changes and ignored files are not copied. Returns the new folder, to pass as `cwd` to `threads.start`, and the full commit id. Fails with `bad_request` outside a Git work tree or in a repository without commits, and `not_found` for an unknown `base`; a failed checkout removes the folder it started. The worktree appears in `workspace.worktrees` of its repository. Arco never removes these worktrees. |
| `workspace.openExternal` | `OpenExternalParams` | `Empty` | Desktop local client only. Opens a workspace folder, terminal, or file in the user's configured external app. |
| `app.notify` | `NotifyParams` | `Empty` | Desktop local client only. Requests a native OS desktop notification when enabled in settings. |
| `app.setBadge` | `BadgeParams` | `Empty` | Desktop local client only. Updates the taskbar overlay or Dock/launcher badge count. |
| `app.presence` | `PresenceParams` | `Empty` | Reports whether this connection's page is visible. Clients send it after `app.hello` and when visibility changes. Background history refreshes that could launch an agent wait for a visible client. |
| `app.checkUpdate` | `Empty` | `UpdateCheckResult` | Checks for newer Arco desktop releases (signed Tauri manifest or GitHub Releases). |
| `app.installUpdate` | `UpdateInstallParams` | `UpdateInstallResult` | Desktop local client only. Fails with `background_work` if sessions or background work are active unless `force` is `true`. Installs a signed desktop update with `update.progress` events and restarts, or opens the release page. |
| `settings.get` | `Empty` | `Settings` | |
| `settings.update` | `SettingsUpdateParams` | `Settings` | Desktop client only. |
| `prefs.get` | `Empty` | `Prefs` | Returns the calling device's UI preferences. The core persists these across client restarts. |
| `prefs.set` | `Prefs` | `Empty` | |
| `remote.status` | `Empty` | `RemoteStatus` | A remote client sees its own device. Only local clients see the pending pairing expiry. |
| `remote.set` | `RemoteSetParams` | `RemoteStatus` | Local client only. Enable with exactly one of `tailscaleServe: true`, `externalUrl` set to an HTTPS origin, or `lan: true` (plain HTTP on the private LAN address, reported as `lanUrl`). Disable with `enabled: false`. The last method started this way is kept in `state.json` for `remoteResume`. |
| `remote.createPairing` | `Empty` | `Pairing` | Desktop client only. |
| `remote.revokeDevice` | `RemoteRevokeParams` | `RemoteStatus` | Remote clients can revoke their own device. |
| `voice.warmup` | `Empty` | `Empty` | Preloads the configured local voice model in memory when recording begins. |
| `voice.cleanup` | `VoiceCleanupParams` | `VoiceCleanupResult` | Sends a transcript to the chat endpoint in `voice.cleanupUrl` and returns the corrected text. Returns the input unchanged when no endpoint is set or the reply does not look like a corrected copy. Clients call it when `VoiceStatus.cleanup` is true. |

## Events

`ServerEvent` in `arco-proto`:

- `thread.event`: for opened threads only; `seq` increases by one per thread. `ThreadEvent` is `item_added`, `item_updated`, `text_delta`, `summary`, `options`, `commands` or `usage`.
- `thread.completed`: the native runtime confirmed a live turn ended with a normal stop reason. Emitted once per turn and never inferred from history, idle status, or startup events. Carries `{ thread: ThreadSummary }` and reaches all connections.
- `threads.upserted` / `threads.removed`: the thread list changed (new session, title, status, link, history refresh). Sent to every connection.
- `agents.changed`: a single agent with a newly observed official rate-limit snapshot. The core also broadcasts the updated agent list via `agents.updated`.
- `agents.updated`, `projects.updated`, `index.progress`, `remote.updated`, `app.navigate`, `voice.progress`, `update.progress`.
- `app.resync`: replace cached lists and snapshots of open threads after a history replacement or missed events.

Listings and searches use the local index immediately. During a rebuild its initial results can be incomplete. `index.progress` reports a scan per agent. `done` means the scan ended, including sessions whose transcripts require sign-in. `threads.upserted` carries newly indexed summaries and changes to links. Open history threads receive item events as their native transcripts change.

## Content rules

- A `text` block is what the user typed, unchanged, including `@path` mentions and `/commands`.
- `file` blocks accompany a mention as a hint. Adapters map them to the agent's native file mention when one exists and ignore them otherwise; a message is never rejected because of them.
- A chosen mention target is inserted into the text, so it reaches the agent as typed and needs no block of its own.
- `projects.list` returns hidden projects too; clients filter on `hidden`. A hidden project hides the threads whose `cwd` is that folder, not threads in its subfolders, which are other projects.

## Client rules

- After `threads.open`, apply only events with `seq` greater than the returned `seq`. On a gap or a reconnect, open the thread again and replace the local copy.
- `text_delta` appends to the text of a streaming `agent_message` or `reasoning` item. For a `tool_call`, append to the first block's terminal output, or to the final text block if there is no initial terminal block. Create a final text block if needed. A following `item_updated` replaces the entire item, including its output.
- Items are ordered by `ordinal`. An `item_updated` for an unknown id is treated as `item_added`.
- A `request` item with `resolution: null` is pending; the thread status is `awaiting_input` while any is pending.
