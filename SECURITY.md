# Security policy

## What Arco can access

Arco launches installed coding-agent CLIs as child processes with your permissions. On Windows the CPUI window connects to the embedded core in memory. The core serves the browser client on loopback by default.

Arco keeps its application files under `~/.arco`, configurable with `ARCO_HOME`. It opens agents' session stores read-only. Explicit actions such as creating a folder or Git worktree can change a project. Arco never silently adds project configuration.

Agents handle their own sign-in. Arco does not collect their login credentials. Windows SSH passwords are stored in Windows Credential Manager only when you choose to remember them. They are excluded from preferences.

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

Paired remote browsers share the UI over HTTPS with strict host-only guards:

- **Allowed**: list/search/open/fork/rollback/rewind threads, send/steer/queue
  or interrupt turns, answer approvals/questions, inspect raw logs, view
  read-only Git status/diff/worktrees and file previews (capped at 256 KiB text /
  4 MiB raster image) **only inside known project roots**, save that device's
  own UI preferences, and revoke its own pairing.
- **Desktop-only (blocked remotely)**: browsing or reading outside known
  project roots, `projects.add` / `projects.remove`, `settings.update`,
  `agents.authenticate`, `workspace.openExternal`, `voice.install` /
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
