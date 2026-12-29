# Codex app-server notes

## Installed protocol

Verified on Windows with `codex-cli 0.169.0`. The npm installation puts the
native executable in a platform package under `@openai/codex/node_modules`.
Arco launches that executable with `app-server` through the shared process
transport and Windows Job Object.

The local reference under `.orchestra/ref/codex-schema` was generated with
`app-server generate-json-schema --out` and `app-server generate-ts --out`.
The `experimental` subdirectory contains the same schema with `--experimental`
for collaboration presets, permission profile selection, and approval choices.

Trimmed handshake and history probe from the installed server:

```text
> {"id":1,"method":"initialize","params":{"clientInfo":{"name":"arco","title":"Arco","version":"0.1.0"},"capabilities":{"experimentalApi":true}}}
< {"id":1,"result":{"userAgent":"arco/0.169.0 (…)","platformOs":"windows",…}}
> {"method":"initialized"}
> {"id":2,"method":"thread/list","params":{"limit":3,"modelProviders":[],"sourceKinds":["cli","vscode","exec","appServer","subAgent","subAgentReview","subAgentCompact","subAgentThreadSpawn","subAgentOther","unknown"],"useStateDbOnly":true}}
< {"id":2,"result":{"data":[{"originator":"codex_exec","source":"exec",…},…],"nextCursor":"<cursor>"}}
```

- Stdio uses one JSON message per line and bare envelopes. A numeric or string
  server request ID can be returned verbatim in the response envelope.
- `initialize.clientInfo.name` became `originator: "arco"` on live scratch
  threads, which the server classified with `source: "vscode"`. Older
  sub-agent records can contain `source.subagent.thread_spawn.parent_thread_id`.
- `thread/list` defaults to interactive sources. Arco sets all known source
  kinds and `modelProviders: []` on every cursor page. `useStateDbOnly` keeps the
  listing from scanning rollouts to repair metadata. Archived history is outside
  this listing because `SessionRecord` has no archived state.
- `thread/start` accepts named `permissions` profiles. It has no reasoning or
  collaboration fields in this version. User-selected effort and collaboration
  mode go on the first `turn/start`. Later edits use `thread/settings/update`.
- `model/list` returned the current provider's catalog. Its reasoning efforts
  are per model. It reports neither prices nor a cheapest-model flag, so the
  live test uses catalog affordability descriptions and the lowest offered effort.
- `permissionProfile/list` returned `:read-only`, `:workspace`, and
  `:danger-full-access`, all allowed on this installation. `collaborationMode/list`
  returned Plan and Default. `configRequirements/read` returned null allowlists
  for approval policies and login methods.
- `skills/list` (0.173) returns each skill's `name`, `path` to its `SKILL.md`,
  `enabled`, `scope` and descriptions; plugin skills are named
  `plugin:skill`. The composer's `@` menu offers the enabled ones and
  insert `$name`, which Codex resolves from the text (`codex-rs/skills`
  `extract_tool_mentions`). Names shared by several skills are inserted as
  `[$name](path)` so Codex picks the exact file. No structured input is sent.
- `UserInput::Mention` selects skills, plugins, apps and MCP servers by path
  (`plugin://`, `app://`, `mcp://`, `skill://`, or a path ending in
  `SKILL.md`). It is not a file mention, so Arco drops `file` hints for Codex
  and the mentioned path stays in the text, as in the Codex TUI.
- `account/read` reported a ChatGPT account alongside the custom model catalog.
  `account/rateLimits/read` returned a snapshot. Rolling notifications can omit
  previously observed fields, so the adapter merges snapshots by limit ID.

## Child sessions

A new Codex conversation gets seven native dynamic tools, unless the user turned
child sessions off in the settings or for this conversation. They act only on
children that the same conversation started, and a child cannot start children of
its own. Other agents get the same tools in [another way](../ARCHITECTURE.md#child-sessions).

| Tool | What it does |
| --- | --- |
| `arco_start_child` | Starts a child with a task, a short `title` in the user's language and optional `agent`, `model`, `effort`, `speed` and `mode`. `worktree` (`changes` or `clean`) gives it a folder of its own. `replaces` names children to archive once it has started |
| `arco_read_child` | Returns the current status or the oldest unread turn. Use `turn` to select one and `next_offset` to continue a reply beyond 8,000 characters |
| `arco_message_child` | Joins the running turn of the child or begins one. `interrupt` stops the running turn first |
| `arco_stop_child` | Stops the child's turn, its own agents and what it has not got from the parent. `end_background` also ends the processes that it left running |
| `arco_list_children` | Lists the children of the conversation, with `archived` also those that were put away |
| `arco_archive_children` | Archives the children in `ids`, or with `all_read` all whose answers the parent has read, except for those in `except` |
| `arco_list_agents` | Lists the agents with their models, efforts and speeds, or only the one that `agent` names |

The default agent is Codex in the parent's profile, with the parent's effective
sandbox, approval settings and workspace roots. `agent=agy`, `model=neon`,
`effort=Extra` starts an interactive AGY child in the parent's project, and
`dario` works the same way over ACP. Names are those that the user sees in Arco or
those of the agent. The target agent
handles its own account and approvals. A child of another agent gets the mode that
comes closest to the parent's access without going beyond it, and `mode=plan`
lowers it to reading. The adapter checks the requested settings before writing the
first prompt. When a name fits nothing or an agent refuses a model, the error
lists those it offers.

Speed tiers belong to the selected model. A parent can see a child's model
name in its own catalogue without knowing the child's tiers. When an explicit
speed cannot be resolved for that model, Arco asks the target Codex account
for its options with the model selected before starting a child. The models
in `arco_list_agents` include their individual speeds where known. The
agent-level list alone cannot rule out a tier for a different model.

**Results.** Every tool that concerns a child answers with JSON:

| Field | Meaning |
| --- | --- |
| `id`, `status` | The child, and `running`, `waiting_for_user`, `completed`, `stopped` or `failed` |
| `turn`, `turns` | The turn that this is about, counted from 1, and how many have ended |
| `reply`, `earlier` | The last text of the turn, and the longer ones before it |
| `next_offset`, `remaining_chars` | Where the rest begins, and how much it is |
| `unread_turns` | Other turns that the parent has not read |
| `message` | What became of `arco_message_child`: `joined_running_turn`, `started_new_turn`, `queued`, `waiting` or `not_confirmed` |
| `model`, `effort`, `context_used`, `context_window` | What the child runs on, and how full its context is |
| `error`, `note` | Why the turn failed, and what the parent should know or do next |
| `worktree` | After a start: its `path` and `commit`, how many `uncommitted_files` came along, and what was left out |
| `replaced` | After a start: which children were `archived`, and which were `skipped` for which reason |
| `ended`, `still_there` | After a stop: what it ended, and what goes on or waits |

A child that has yet to start has an `id` that begins with `starting:` and the
status `starting`. `arco_list_children` gives each child with its title, agent,
model, status, number of turns, unread turns, use of its context and worktree.
At rest the status is that of the last turn as Arco saw it end, also after a
restart. `idle` means that Arco has no record of that end.

Start and message calls return startup and delivery status. Arco tells the
parent when the child answers, and the parent reads the reply with
`arco_read_child`. Use `report: false` on a message to suppress its notification.
Codex keeps the original tool definitions of an existing thread. For older threads,
start, read and message calls accept the former boolean `wait` argument. Both values
use the same asynchronous delivery as new calls. New definitions omit the argument.
[Architecture](../ARCHITECTURE.md#child-sessions) describes delivery. The code is in
[hosted_children.rs](../../crates/arco-core/src/sessions/hosted_children.rs) and
[child_reports.rs](../../crates/arco-core/src/sessions/child_reports.rs).

**Messages during a turn.** Checked with Codex 0.179.0 and a model fixture on
this computer. While a tool runs, Codex takes a `turn/steer` up after it, in the
same turn. While it writes a reply, it drops that reply and begins anew. So news
about a child waits until a tool runs, and what a parent or the user writes does
not wait. Codex refuses a steer with `-32600` once the turn is over, or while it
only compacts. It does not have the message then, so Arco can send it again. When
a turn is stopped, Codex forgets what it had accepted and not taken up. The
adapter reports such messages as `Unread`, but none after a turn that ended by
itself, because Codex can still have those.

**Access.** A parent writes to a child only while the child may do no more than
the parent. After the user gives the child more, only the user can write to it.

A Codex child with a worktree of its own gets only that folder as
`runtimeWorkspaceRoots`. Codex 0.179.0 makes every folder named there writable, so
with the parent's roots the child could write in the parent's checkout. Checked
with `thread/start` alone: roots `[own]` answer with `writableRoots: []`, and
`[parent]` with `writableRoots: [parent]`. The `environments` of the parent name a
folder and roots as well, and Codex adds those to the writable ones. So the child
gets them with its own folder in the place of the parent's, and Codex answers as
if the list had been left out. The adapter compares the answer with the parent's
access before it sends the task.

**One program for several.** Conversations of a profile share an app server, so
the processes that a child left running cannot be told from those of others. For
such a child Arco counts the commands that are still open in its timeline, and
only the user can end them.

**Definitions stay.** Codex saves the tool definitions on the thread, and
`thread/resume` cannot replace them. A conversation keeps the definitions of the
version that created it. Calls to start, message or read that include the old
`wait` argument return an unknown-argument error. After the
user has turned child sessions off, a conversation still has the tools, and Arco
refuses `arco_start_child` and `arco_message_child` there.

A conversation that was created without the tools gets them from Arco's tool
server. `thread/resume` and `thread/fork` take it as `mcp_servers.arco` in
`config`, beside the servers of the user. Codex ignores the new `config` while
another client follows the thread, so Arco uses one token per conversation.
`dynamic_tools` on the first line of a rollout tells which tools a conversation
was created with. A fork has those of its source.

**Loading again.** When `thread/resume` brings another `config` for an idle
thread, Codex 0.179.0 unloads that thread first and tells every connection so,
with `thread/status/changed` and `notLoaded`, before it answers. That end
belongs to the session before. Arco ignores it until the answer is there.

**Order of settings.** Codex answers `thread/settings/update` before it reports
the change with `thread/settings/updated`. A report ahead of the answer is about
an earlier change, so Arco applies both in the order on the wire.

`agy -p` run from a command is a separate CLI conversation. It cannot ask for
permission: a tool that needs one is refused, and the run ends without a reply.
Arco lists such a run as failed. A message in that session continues it, and
then Arco can ask.

For a native worker, Arco checks the owning app-server's
`thread.canAcceptDirectInput`. A denied or unavailable capability keeps the
worker read-only. Explicit steering requires a confirmed active native turn. Arco follows their native IDs and
activity notifications. Opening a worker can read its status and inference
settings from the parent's existing app-server without resuming the worker.

## Stored history

Codex 0.179 keeps a conversation in `sessions/…/rollout-<time>-<conversation>.jsonl`
and, when the user goes back in it, in further files
`rollout-<time>-<conversation>_<file>.jsonl`. It compresses files to `.jsonl.zst`
later. The first line (`session_meta`) says how to read a file:

| Field | Meaning |
| --- | --- |
| `history_mode: paginated` | The file holds whole items (`item_completed`). Older ones hold only events |
| `history_base` | The file before, by its own id, and the first line of it that does not count any more |
| `forked_from_id`, `forked_from_ordinal_exclusive` | Where a fork left its source |
| `attached_thread` | A side conversation. It does not show what it was started with |
| `subagent_history_start_ordinal` | The first line of a child's own history. What its parent knew stands before it |

`thread_history_<n>.sqlite` holds the same items for readers, by the id of the
file, not of the conversation. `thread_history_projection_state` says how far
Codex has gone through a file, and `thread_turns` how and when turns ended, with
`error_json` for those that failed. Nothing there says which file is the newest.
`rollout_path` in the state table does.

Files and table write the same item in different styles: `CommandExecution` with
a list of words and `aggregated_output` against `commandExecution` with one line
and `aggregatedOutput`. Codex joins the words with the rules of a shell and
hides what looks like a secret. Arco does the same when it reads a file.

## Validation

Desktop BTW requires Codex app-server 0.177.4 or later. Its `thread/fork` uses
`ephemeral: true` and `excludeTurns: true` through the source's app-server.
The source's app-server must be running. Opening or sending to a side panel
does not launch another Codex process.
`excludeTurns` affects the response, so the native fork retains its inherited
history. The side fork uses a known completed turn boundary when available.
During the first running turn the server can fork the persisted prefix without a
turn cutoff. The desktop sends visible progress that the fork missed in a
separate quoted reference with the next side question.

The side chat takes the model, effort and speed from the observed running turn
when available. For a quiet thread it reads the configured model and reasoning
effort from `thread/read` and takes known speed from the live session's native
start, resume or settings response. `thread/read` has no speed field. An explicit
null tier reports Standard and the Fast alias reports `priority`. The fork
keeps these settings for source verification. GPT-6.2 Sol side questions can
override effort and Standard/Fast speed on the child's `turn/start`. The side
reader checks native notifications against that turn's effective values.
When speed is unknown, Arco omits the fork override
and accepts a fork that reports Standard. If the native fork cannot honor a
known tier, Arco releases it before sending a prompt. A source setting change
requires a fresh side handle. A detached thread has no per-turn inference
telemetry.

The fork confirms the effective model, provider, effort and speed when known,
read-only sandbox, and never-approve policy before any prompt is sent. Thread-local config
disables shell, image viewing, configured MCP servers, apps, plugins, hooks,
delegation and other active integrations. The side turn uses the same
restrictions and routes host requests to a deny response. A fork inherits the
parent's dynamic tools, and no fork option removes them. Arco refuses each call
with a failed tool result, so nothing runs and the side turn can still answer.
Codex can report its own `list_mcp_resources` and `list_mcp_resource_templates`
as MCP items. Arco ignores these notifications from `codex` and keeps the
answer and follow-up context. Resource reads, other MCP calls, commands, file
changes, multi-agent calls, web searches and image generation still end the
side chat. The error names the item type and any server or tool name
that is a short plain identifier, never arguments, commands or paths.
`thread_unload_delay_secs: 0` is set only in
the ephemeral fork's configuration. Closing an active side turn sends
`turn/interrupt` for that turn and `thread/unsubscribe` for that fork. The
provider's account quota remains the quota for the same account.

The fake app-server verifies bare envelopes, the exact prompt payload, explicit
option forwarding, command approval, live terminal output, steering, interruption,
usage, history paging and reading, resume, and recovery after process exit.
An excerpt from its approval exchange with the adapter:

```text
< {"id":"server-command","method":"item/commandExecution/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"command","availableDecisions":["accept","decline"]}}
> {"id":"server-command","result":{"decision":"accept"}}
< {"method":"item/commandExecution/outputDelta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"command","delta":"approved\n"}}
```

The November 23, 2026 live run read 45 items from an existing `exec` thread and
listed two 50-thread pages. The scratch thread answered `OK`, resumed by ID,
and returned the same answer on readback. The second live turn received a
permission interaction whose displayed detail did not contain the expected
scratch marker. The test stopped before replying, and a read-only probe later
reported that turn as interrupted. The original approval envelope was unavailable
after exit. The test now also checks the associated command item and prints a
trimmed approval envelope on failure. Those diagnostics are pending a future
live run.

## Native settings in Arco

What a Codex user can choose, and where it is in Arco. Arco passes a choice to Codex only
after the user changes it.

| Setting | Codex field | In Arco |
|---|---|---|
| Model | `model` | Composer model picker |
| Reasoning effort | `effort`, per model `supportedReasoningEfforts` | Composer thinking level |
| Speed | `serviceTier`, per model `serviceTiers` | Composer → more options → Speed. Standard sends `default`; the other choices and their names come from the model. Hidden for models without tiers and when the Codex `fast_mode` feature is off |
| Collaboration mode | `collaborationMode`, `collaborationMode/list` | Composer mode |
| Sandbox profile | `permissions`, `permissionProfile/list` | Composer mode |
| Approval policy | `approvalPolicy` | Composer approval slot |
| Sandbox (Codex without profiles) | `sandbox`, `sandboxPolicy` | Composer mode |
| Web search routing | `useSearchMcp` | Omitted so Codex applies its existing routing and managed settings |
| Reasoning summary | `summary` | Not offered; follows `model_reasoning_summary` in the Codex config |
| Approval reviewer | `approvalsReviewer` | Not offered; approvals stay with the user |

`node scripts/check-native-options.mjs codex` compares the installed app-server schema (with
`--experimental`) with the decision recorded for every field of `thread/start`, `thread/resume`,
`turn/start`, `thread/settings/update` and `Model`, and checks that each request still has the fields
Arco sends in it. Run it after Codex updates; a new or missing field fails the check until it is
recorded there.

## Signing in and out

`account/login/start` with `chatgpt` returns the page to open, and with
`chatgptDeviceCode` the page and a one-time code. The app server keeps waiting
until `account/login/completed` reports the result, and `account/login/cancel`
gives it up. `account/logout` signs out. `account/read` names the email and plan.
All of this happens in the app server of that agent's `CODEX_HOME`.

## Contract gaps

- API key and externally managed token modes of `account/login/start` require
  credentials supplied by the client, so those stay in Codex's own sign-in flow.
- `Question` carries the optional-field flag but has no secret marker or structured
  JSON schema field. The adapter supports ordinary user-input questions and primitive
  MCP form fields, and rejects requests for secret input. URL elicitations surface
  the URL in the request detail. `RequestBody` has no dedicated browser action.
- `Agent::options` has no provisional model argument. The initial effort list
  follows the default model. An attached session refreshes the effort choices
  when the model changes.
- The shared transport logs complete wire envelopes in memory and has no
  per-method redaction. The adapter starts the native browser flow and does not
  submit credentials. The wire excerpts here omit account details, local paths,
  provider model IDs, and history contents.
