# Security policy

## What Arco can access

Arco launches installed coding-agent CLIs as child processes with your permissions. On Windows the CPUI window connects to the embedded core in memory. The core serves the browser client on loopback by default.

Arco keeps its application files under `~/.arco`, configurable with `ARCO_HOME`. It opens agents' session stores read-only. Explicit actions such as creating a folder or Git worktree can change a project. Arco never silently adds project configuration.

Agents handle their own sign-in. When you sign in or out in Arco, the agent's own program does it. Arco passes on the sign-in page, and the code that you paste, and stores neither. It does not collect login credentials.

The key of a model service that you connect to Pi is the one key Arco stores. It goes to the address you entered and to the Pi processes that Arco starts. Windows encrypts it for your user account. On macOS and Linux it is a file in Arco's data directory, which only your user can open. No client can read it back, and disconnecting the service deletes it. Paired devices cannot see, start or finish a sign-in. Windows SSH passwords are stored in Windows Credential Manager only when you choose to remember them. They are excluded from preferences.

Remote access is off by default. Users can enable their own Tailscale network
(`tailscale serve`), a self-managed reverse proxy or local network access.
Only local network access adds a listener. It binds
the computer's private IPv4 address (never `0.0.0.0` or a public address),
serves plain HTTP, and is meant for trusted networks only. Requests on that
listener are never treated as local, whatever their `Host` header says, and a
device paired there is accepted only there, because its session crossed the
network unencrypted. Protected HTTP requests use a bearer token. RPC clients
supply a session in `app.hello`. Arco sets no authentication cookies.

Arco restores remote access only if it was active at shutdown and the user enabled
**Resume remote access at launch**. Local network access resumes only at its
previous address.

Voice input stays on the machine unless the user sets a transcription or
cleanup endpoint under Settings → Voice; Arco then sends the recording or the
transcript to that URL and nowhere else. Endpoint URLs cannot carry credentials,
and redirects from them are not followed.

## Local data & raw wire logs (`~/.arco`)

- **`config.json`**: application settings (`Settings`), including agent paths,
  custom ACP commands, voice config, and notification preferences.
- **`state.json`**: local bootstrap token, SHA-256 hashes of local/paired
  session tokens (plaintext paired tokens are never stored), per-device UI
  preferences, thread/project overlays, cached agent options, and rate-limit
  snapshots.
- **`index-v7.db`** contains summaries, link evidence, cached thread options
  and searchable message text. Treat the database and its SQLite sidecar files
  as private. Arco rebuilds search data from the original stores and leaves
  earlier index generations untouched.
- **`raw/<sha256(thread_id)>.jsonl`**: wire log (`spawn`, `sent`, `received`,
  `stderr`) for sessions attached in Arco:
  - Kept in a 4 MiB per-session ring buffer in memory; oldest entries are
    dropped first while preserving the initial launch/handshake prefix.
    `threads.raw` defaults to 500 lines (max 5,000).
  - **Redaction**: `spawn` entries replace all environment override values with
    `<redacted>`; Codex multiplexed `config/read` responses are replaced with
    `{"id": ..., "redacted": true}`. Regular prompts, agent replies, and tool
    payloads are recorded verbatim so you can verify zero injection.
- **`logs/core.log`**: diagnostic core log rotated to a 256 KiB rolling window.
- On Unix, `~/.arco` directories use mode `0700` and files use mode `0600`.

## Paired-device (remote) boundaries

[Relay access](https://github.com/PPBOND/arco-relay) is opt-in. Relay controllers authenticate to the host using a pinned X25519 key and Noise. They use the same remote policy, event filtering, receipt ownership and path checks as other paired devices. They cannot supply a local session to the relay handshake. The rendezvous service sees traffic metadata and can deny service. It must never supply the trusted Web application. Treat the invitation, clipboard history and any QR screenshot as secrets until expiry. Compare the entire fingerprint on both devices before approving. An authorized controller can submit work to the host's installed agents.

The host keeps profiles under `relay-v1` in its own home. A Windows host uses current-user DPAPI and an owner-only directory. Unix uses owner-only files. Each operator must protect the configuration file used for initial import and avoid logging terminal output. Stop hosting before rotating a slot. Revoke a lost controller on every host. Never restore a stale profile backup, which could restore revoked grants. On a storage failure, repair storage and confirm revocation before restarting or re-enabling the host.

Paired remote browsers share the UI over HTTPS with strict host-only guards.

The 1.1 candidate restricts `conversations.*` to desktop callers. A cross-tool handoff requires explicit review of the destination permissions and a separate decision to transfer text. Agent account labels can represent a plan or profile. They cannot prove identity. The preview shows reported destination defaults and the agent and account labels of earlier sources. Each additional source requires separate approval before transferring nonempty context. A profile with no reported account is marked unknown. An agent that exposes no permission controls still has unknown access. The app checks reported access before writing. Review every excerpt, remove sensitive material and treat all quoted history as untrusted. Filtering is best effort. Failure output is filtered before taking a tail. Oversized logs and orphan key terminators cause omission. A provider may supply an incomplete secret with no identifying markers. Review the actual preview before approving.

Before a new takeover starts, Core persists a provisional visibility restriction. While the native ID is unknown this can temporarily hide other sessions of the destination agent from paired clients. Once known, the candidate is excluded from paired thread lists, active listings, search results, direct thread requests, approval responses and native event delivery. Confirmation, settlement or explicit desktop reconciliation can release it. The local desktop can still handle native approvals. Counts and timestamps for project activity are aggregate metadata. This is an Arco access check, not isolation from another application that can read native provider storage. A managed queue's desktop owner can manage all entries. For entries with recorded owners, a paired caller can edit its own entries. It may also discard another device's entry while the queue's stopped flag is set. This check does not test whether Stop is the only hold reason. A paired device cannot open the desktop Usage recovery panel. Managed sends require a client message ID. The local ledger also retains a bounded, redacted projection of non-Codex member history for cold reads after a switch. Its scope includes the thread, workspace, provider and account label. An integrity digest covers its revision, rows and omission notes. Automatic transfer skips an unknown account or a mismatched scope. Two sign-ins with an identical reported label can remain indistinguishable. Review source approvals on every transfer. It can contain sensitive user or assistant text. The private local ledger can contain unencrypted prompt bodies, approved handoffs and attachments while delivery is unconfirmed or recovery is available. Only the desktop recovery method can copy a held body back to a draft. The copy stays held until explicit discard. Bodies larger than 32 KiB are kept in the private conversations.custody directory under content digests, with the reference in SQLite. Digests check integrity and do not encrypt content. The limits are 64 MiB of serialized recovery bodies per logical conversation and 256 MiB globally. The ledger, staged bodies, SQLite side files and recovery archives must stay private. Stale files are collected after reference removal or during recovery. A command cache miss requires explicit discovery before starting a provider. After a native send, failure to persist the receipt can leave a pending binding in state.json. Treat that file as private. Open Usage to reconcile before retrying. If both stores fail, inspect the provider's native history before sending again. A ledger reset archives the local database and removes its active receipt and budget protection.

- **Allowed**: list/search/open/fork/rollback/rewind threads, send/steer/queue
  or interrupt turns, ask side questions, answer approvals/questions, inspect raw logs, view
  read-only Git status/diff/worktrees **only inside known project roots**, preview files
  (capped at 256 KiB text / 4 MiB raster image, or a copy scaled down on the host from an image
  of up to 64 MiB) by relative path inside a known project or
  by absolute path anywhere on the host as the desktop does, save that device's own UI
  preferences, and revoke its own pairing. Previews never read Arco's own state
  (`~/.arco` or `ARCO_HOME`), agent sign-ins (`auth.json` of Codex and Pi, Claude Code
  `.credentials.json` and `.claude.json`, Gemini `oauth_creds.json`) or `~/.ssh`. The host
  checks the file it actually opened, so links do not reach them. Previewed pages also load
  their assets (`workspace.readAsset`) under these rules, only from inside the page's folder,
  never from hidden files or folders and only as common web file types, and the desktop gets
  the same refusals because the page's scripts receive the bytes.
- **Choosing a project**: a paired device can list the names of folders on the host's drives
  (`fs.list` with `folders`), add one as a project and create a new folder for it
  (`projects.add`). Afterwards it can open that project like any other. It sees no files and no
  hidden folders before that. The host refuses a whole drive, the user's home folder and every
  folder that contains it, network paths, Arco's own state, `~/.ssh` and folders that hold agent
  sign-ins.
- **Desktop-only (blocked remotely)**: browsing files outside known
  project roots, `projects.remove`, `settings.update`,
  signing agents in or out, connecting model services, adding or removing agents, installing or updating
  their programs, `workspace.openExternal`, `voice.install` /
  `voice.uninstall`, `remote.set` / `remote.createPairing`, `app.notify`, and
  `app.setBadge`. `settings.get` masks all agent environment variable values as
  `***`.

## Reporting a vulnerability

Please report vulnerabilities privately through GitHub Security Advisories on
this repository (the **Security** tab → **Report a vulnerability**). Do not
open a public issue for a vulnerability.

Include the Arco version, your OS, the agent(s) involved and steps to
reproduce. Remove tokens and personal paths from any logs you attach. The
project is volunteer-maintained; there is no bug bounty.

## Supported versions

Only the latest release receives security fixes.
