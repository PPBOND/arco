# Pi

Arco drives [Pi](https://pi.dev) through its own RPC mode, `pi --mode rpc`, and reads stored conversations from Pi's session files. Checked with Pi 1.11.0 on Windows. The adapter is [arco-agent-pi](../../crates/arco-agent-pi/src/lib.rs).

## Processes

- A conversation that is worked on has one process: a new one starts in its folder, `--session <file>` continues a stored one and `--fork <file>` copies one as a whole. Closing the conversation ends the process.
- Listing, opening and searching read the JSONL files under `sessions` in Pi's agent folder and start nothing. The file name carries the session's ID, so conversations keep the `pi:<id>` they had when Arco still used the `pi-acp` adapter.
- Typing the first message of a new conversation starts Pi ahead of time. The send takes that process over if the folder and options still match within 60 seconds.
- On Windows npm installs Pi as `pi.cmd`. Arco runs its script with Node.js itself, which saves one process and passes arguments unchanged.

Arco used `pi-acp` before, which runs Pi's RPC mode behind a second Node.js process. Opening a copy of the same session until it takes a message, on one Windows PC:

| Session file | `pi --mode rpc` | `pi-acp` |
| --- | --- | --- |
| 1.1 MB | 340 ms, 119 MB in 2 processes | 548 ms, 222 MB in 4 processes |
| 6.4 MB | 422 ms, 150 MB | 668 ms, 276 MB |

## What maps to what

| In Arco | In Pi |
| --- | --- |
| Model, thinking level | The models of every provider Pi has credentials for, and the levels of the chosen model |
| Message during a turn | Steering |
| Stop | Abort |
| `/compact` | Compaction, which takes instructions |
| Question cards | Dialogs of extensions |
| Copy a conversation | The whole conversation. A copy from an earlier turn is not offered. |

Pi refuses messages while it compacts the conversation, also in the middle of a turn. News about [child sessions](../ARCHITECTURE.md#child-sessions) and the words of a parent wait for the end of that. A stop clears Pi's queue first, and the adapter reports what Pi had not read as `Unread`.

Pi reports itself as an ACP agent to Arco's clients (`AgentKind::Acp`), because older clients reject a kind they do not know.

## Permissions

Pi runs every tool without asking. Arco adds the choice with an [extension](../../crates/arco-agent-pi/src/access.ts) that it passes with `--extension`. The extension holds each tool call, also those that scripts and other extensions make, and Arco decides ([access.rs](../../crates/arco-agent-pi/src/access.rs)).

| Level | Runs without a question |
| --- | --- |
| Ask every time (`ask`) | Reading and searching |
| Accept edits (`accept-edits`) | Also edits in the conversation's folder, except in `.git` and `.pi` |
| Never ask (`never`) | Everything, as Pi does by itself. This is the default. |

The level can change during a turn. **Never ask** also lets waiting calls go. **Allow for this session** on an edit moves the level to **Accept edits**, and on another call it remembers that tool and command. Neither outlives the session. The tools for child sessions run without a question, because Arco decides about them itself. A tool of another server that only has such a name is asked about. If the extension does not load, only **Never ask** is offered. After a switch from another agent Pi may do no more than that agent could.

## Model services

A gateway of the user's own, such as Magpie or LiteLLM, needs an address and a key and no sign-in. Settings → Agents → Pi connects it, and so does the composer while Pi has no model.

- Arco asks `<address>/v1/models` for the models and keeps those that can hold a conversation. If the service does not list them, the user enters their names. **Refresh** on Settings → Agents asks again.
- Pi gets the services from an extension that Arco passes with `--extension` when a process starts. Nothing is written into Pi's own `models.json`, `auth.json` or settings. The list of services is a file in Arco's data directory. The keys come in an environment variable, which the extension removes before a tool can run.
- Unless the user picks an interface, a model's name decides it: Claude models use Anthropic Messages, GPT models OpenAI Responses and all others OpenAI Chat Completions. Context size and thinking levels come from Pi's own catalogue when it knows the model.
- Every reply in a Pi conversation names its provider. If another app connected Pi to a gateway, that connection ends with the app, and its conversations name a provider that Pi started by Arco does not know. Settings show such a provider as not connected. Connecting it there keeps its ID, so those conversations go on with it.
- The key is stored in `service-keys.json` in Arco's data directory. Windows encrypts it for the user's account. On other systems only the user can open that directory. Plain `http` is accepted only for this computer and the local network.

## Signing in

Pi keeps a sign-in for each model provider, and `pi auth login <provider>` insists on a terminal. Arco opens one in a window of its own and waits until the command ends. What the user types there, such as an API key, never passes through Arco. `pi auth logout <provider>` removes one again.

Pi lists the models of no provider without credentials. Arco learns from that list which providers are signed in, and starts Pi once during detection to read it.

## Tests

`cargo test --locked -p arco-agent-pi` runs a fake Pi. The live test is opt-in and needs an installed Pi with a model it may use:

```sh
ARCO_PI_MODEL=<provider>/<model> cargo test --locked -p arco-agent-pi --test live -- --ignored --nocapture
```

Set `PI_CODING_AGENT_DIR` to a disposable folder for it. A `models.json` there can point to a local mock model, which costs nothing.
