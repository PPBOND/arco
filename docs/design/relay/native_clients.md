# Arco Relay v1 · Native controller implementation design

**Revision 2 · Required companion to the [relay protocol](arco_relay_analysis.md).** Windows native control and installable phone clients are release requirements. The proposed phone targets are both Android and iOS. Their UI uses platform controls. The relay service, host adapter and shared native connection code are Rust. The Web client remains supported. This proposal supersedes the earlier deferral of native clients.

## 1. First-release contract

| User journey | Windows CPUI | Android | iOS | Required host behavior |
|---|---|---|---|---|
| Add host | Paste invitation in a local dialog | Scan inside app or paste | Scan inside app or paste | Issue single-use invitation, compare fingerprint, approve locally |
| Choose machine | Local or saved remote in sidebar | Hosts tab | Hosts tab | Return authenticated identity and allowed projects |
| Start and resume | Existing conversation controls | Project → new chat or recent thread | Same navigation, native navigation stack | Use installed agent, account and project on selected machine |
| Interact | Prompt, steer where supported, stop, review queue, answer questions and approvals | Same required actions | Same required actions | Agent capabilities and current pending request decide actions |
| Review results | Native timeline, older pages, files and diff | Virtualized conversation and read-only preview | Virtualized conversation and read-only preview | Paired visibility, resolved roots and size limits |
| Disconnect | Retain local job and return to local view | Lock, suspend, resume and reconcile | Same | Host keeps running independently |
| Remove access | Local host revokes any of its devices. Controller can revoke itself | Self-revoke or forget locally | Same | Only durable authenticated removal is called revocation |

**Concrete acceptance story.** Machine A hosts project Alpha. Machine B runs its own local task and controls A in its existing Arco window. An Android phone and an iPhone are paired separately to A. B starts a turn on A, the Android phone answers its pending approval, and the iPhone checks a diff. B switches back to its still-running local task. Removing the Android phone on A closes only that device. The iPhone remains usable. No participant shares agent credentials. Each controller can then select host C without mixing its state with A.

No web wrapper, remote desktop streaming, general tunnel, account provider or permanent mobile background service is needed. OS push and store publication are outside this design. A suspended phone will discover new approvals on resume. No promise of background delivery.

## 2. Code evidence and module boundaries

The working tree on top of `b470ca2` contains uncommitted Windows and Core changes. Symbol references below refer to that working tree. The tracked app roots inspected were `apps/desktop`, `apps/web` and `apps/windows-cpui`. No tracked Kotlin, Swift or UniFFI implementation was found. Budget for application setup, navigation, accessibility, packaging and real hardware.

| Existing code | Change and invariant |
|---|---|
| [backend.rs](../../../apps/windows-cpui/src/backend.rs) 42–69, 153–221 | Add `Endpoint::Relay` and `Socket::Relay`. The relay transport returns authenticated UTF-8 messages or a closed/error state. Leave `DesktopFrame` and direct `Web` untouched |
| [Backend command and update types](../../../apps/windows-cpui/src/backend.rs) 225–253, 349–384 | Scope commands, replies, events and mailbox by target. Existing local command channel is unbounded. New remote queue is bounded before enqueue. Use the existing backend runtime |
| [connection.rs](../../../apps/windows-cpui/src/backend/connection.rs) 249–303 | Current endpoint loop sends hello with session, presence and a 500 ms retry delay. Add relay-only identity, retry and cancellation. Keep SSH/local behavior |
| [client.rs](../../../apps/windows-cpui/src/backend/client.rs) 184–213, 256–286 | Existing request table matches by numeric ID, limits pending to 32 and reports unknown delivery. Keep one table per current circuit, one owner of retry decisions |
| [RPC types](../../../crates/arco-proto/src/rpc.rs) 143–184 | `HelloParams.session` optional. Verify `AppInfo.remoteClient` and protocol version. Do not treat remote home/data directories as local paths |
| [Thread types](../../../crates/arco-proto/src/rpc/threads.rs) 35–58, 89–98, 142–184, 314–318 | Keep snapshot sequence, queue, stable client IDs and request ID. Preserve u64 across FFI |
| [Thread controls](../../../crates/arco-core/src/sessions/controls.rs) 156–189 | Core serializes respond and checks the pending map. Generation is captured at dispatch. Add an incarnation guard for stale views across reattachment |

### 2.1 Proposed dependency direction

```mermaid
flowchart TD
    CP["Windows CPUI"] --> RC["relay-client · Rust transport"]
    K["Android Compose"] --> F["Mobile bindings · UniFFI"]
    S["iOS SwiftUI"] --> F
    F --> M["mobile-controller · typed Rust facade"]
    M --> RC
    M --> P["arco-proto · RPC types"]
    CP --> P
    RC --> C["relay-channel · handshake and records"]
    H["Arco host adapter"] --> C
    W["Web worker"] --> U["WASM channel facade"]
    U --> C
    C --> T["relay-wire · control schemas"]
    R["Standalone relay binary"] --> T
```

**Implementation boundary.** Prefer a repository-local Rust workspace member for the client and protocol during integration, with isolated publishable server packaging. No new Git repository is required to test this. The server depends only on wire and networking code. No host binary, store or agent adapter in the mobile dependency graph. Cross-build `arco-proto` with transitives before committing to its use on phones. Gate TS exports and host-only dependencies by build feature only if they block these targets. Keep one authoritative RPC schema, never maintain hand-copied mobile protocol definitions.

| Unit | Owns | Must never own |
|---|---|---|
| `relay-wire` | Register, connect, accept, ready, fixed sizes and wire version | App RPC types or UI dependencies |
| `relay-channel` | Noise state, verified peer identity, record framing and limits | DNS, relay credentials, user interface |
| `relay-client` | Outbound WSS, control handshake, timeouts, one circuit generation, bounded reader/writer and authenticated transport | RPC retry, window selection or app credentials |
| Windows backend | Windows request table and conversion to scoped CPUI updates | A second mobile controller runtime |
| `mobile-controller` | Typed RPC, pending requests, reducer, paging, diff of visible UI changes and receipt recovery | Platform UI objects or platform key persistence |
| `mobile-ffi` | Generated Kotlin/Swift bindings and explicit value conversions | Custom crypto or a generic `call(method, json)` API |
| Kotlin / Swift | Navigation, secure persistence, lifecycle, scanner, viewport and accessibility | Independent Noise implementation or second reconnect loop |

**Why this split.** Direct Rust reuse preserves the Windows in-memory path and its optimized history representations. Mobile never links CPUI. A single shared UI framework would add a new renderer and platform bridge to Windows. Separate Swift and Kotlin networking stacks would duplicate handshake and recovery logic. Keep generated bindings small enough to review by public method list.

## 3. Identity, pairing and persistence

### 3.1 Exact invitation

Encode a native QR or paste string as `ARCO1.` followed by unpadded base64url of UTF-8 JSON. Limit the whole string to 2,048 ASCII bytes. Reject duplicate keys, trailing data, unsupported version, noncanonical lengths, expired offers and URLs with credentials, query, path other than root or fragment. V1 accepts an HTTPS origin, converted to WSS for fixed protocol paths. Normalize DNS to lowercase ASCII and omit default port 443. Do not follow redirects or use a custom URL scheme carrying a PSK. Never fetch content from an invitation. Show the relay host and port before opening a socket.

| Field | Wire meaning | Persistence |
|---|---|---|
| `v` | Integer 1 | Schema support only |
| `origin` | Canonical HTTPS relay origin | Card metadata |
| `route` | 24 random bytes, base64url | Protected local card, never in URL |
| `hostKey` | 32-byte static X25519 public key | Trust anchor pinned on successful confirmation |
| `inviteId` | 16 random bytes | Pending pairing only |
| `psk` | 32 random bytes | Memory only, clear on consumption or cancel |
| `expiresAt` | Unix milliseconds, advisory on phone | Host enforces monotonic deadline, including confirmation |

**Concrete formats.** The browser option uses the identical package as a fragment on the trusted Web origin. The native scanner expects the raw package. Refuse arbitrary links and static QR screenshots stored by the app. Offer manual paste on camera denial. Use OS-controlled paste, never read clipboard in background. Clear the input on submit, close or background. Explain that external clipboard history and screenshots can retain the invitation. A device key is distinct from the relay host registration token. Phone apps never receive the latter.

### 3.2 Trust lifecycle

```mermaid
sequenceDiagram
    participant U as User
    participant P as Native app
    participant V as Device vault
    participant H as Windows host
    U->>P: Scan or paste temporary invitation
    P->>P: Validate and show destination
    P->>V: Seal fresh device key under pending card
    P->>H: IKpsk1 via relay and encrypted confirm
    H-->>U: Show fingerprint and allow or deny
    P-->>U: Show same fingerprint
    U->>H: Confirm locally
    H->>H: Persist public key and device ID
    H-->>P: Encrypted paired result
    P->>V: Mark pending card active
    P->>H: Fresh IK then hello
```

**Crash-safe registration.** First create the secure key entry, then atomically store pending metadata. Never send a pairing message if either write fails. If the grant commits but the phone loses its ACK, try IK once with the same pending key on resume. Only a verified host can activate the card. If the result remains ambiguous, keep the card as pending with retry and locally forget actions. No silent new key. An unused orphan key can be collected when no card or live session references it. An active card whose key is missing becomes locked and requires explicit re-pairing.

| Platform | Local data protection | Lifetime |
|---|---|---|
| Windows | Current-user DPAPI blob plus per-user ACL, using a separate controller namespace from host credentials | Lock screen hides UI. Shutdown clears working keys. Do not roam credentials |
| Android | Keystore non-exportable AES-GCM wrapping key per profile, randomized nonce per write, bind card ID and schema as AAD, private no-backup storage | Require unlocked access, fail closed on key invalidation. Avoid exporting a software X25519 key as a hardware guarantee |
| iOS | Keychain item scoped to application, `WhenUnlockedThisDeviceOnly`, no synchronization. Store bounded encrypted local metadata under file protection | On first run without matching app installation record, ignore leftover keychain entries. Explicit cleanup on forget |
| Browser | Independent origin and wrapping policy in main design | No shared credential with installed apps |

Use a random local `cardId` for vault lookup. Store profile schema, card ID, canonical origin, route, host key, device ID when confirmed, local label, state and last successful timestamp. Device identity is scoped to the host key and device ID, never to display name. Full key match is required on every reconnect. The short comparison string only assists human confirmation. Duplicate add of an already paired machine offers opening its card. Changing an endpoint requires fresh local trust enrollment under the v1 policy.

Keep shared secrets in Rust for a live connection. Platform vault integration necessarily handles a short-lived key buffer at unseal time. Use byte arrays, avoid strings and debug formatting, clear mutable copies and document that managed runtimes may retain copies. Never persist active Noise counters or resume an interrupted handshake. Use the operating system trust store for native TLS verification, including hostname, validity and chain checks. Test root-store behavior on every supported OS.

## 4. Windows native controller

### 4.1 Host and controller coexistence

**Implementation.** Each opened computer is a complete native view: its own `Conversation` with a relay backend (`Socket::Relay`), timeline, side chat, panes and device-local drafts, rendered in place of the local view. Per-view state is therefore separated by construction instead of by a target key on every field. Global widget keys carry the shown view's scope. The device list, window appearance, layout and SSH terminals stay with the local view and are shared, never written to a host's preferences. A hidden view keeps its circuit, is drained at a low rate and is not laid out. Answers and Stop read `threads.relayActions` immediately before sending. Its notifications are shown by the local window.

Keep the local backend and host lifetime rooted at application startup. The sidebar target picker owns exactly one foreground selection. Display a fixed Local entry plus saved host cards. Selecting a remote opens a native workspace with its own project list, composer and permission state. Local settings and relay administration always target the local Core, even if a remote conversation is selected. Show the trusted target name above the composer and every approval. Disable remote actions while the active generation is unresolved.

```mermaid
sequenceDiagram
    participant UI as CPUI
    participant L as Local backend
    participant B as Remote backend
    participant A as Host A
    UI->>L: Start local work
    UI->>UI: Save local viewport and draft, select A
    UI->>B: Connect using card A and new generation
    B->>A: Verified IK then hello without local session
    A-->>B: AppInfo with remoteClient true
    B-->>UI: Scoped connection and project update
    L-->>UI: Local job completion in local inbox only
    UI->>UI: Select Local and advance generation
    UI->>B: Cancel remote circuit and release pending reads
    B-->>UI: Late update for A discarded
    UI->>L: Restore local view and refresh
```

**Backend changes in order**

1. Introduce `Target = Local | Remote(CardId)` and `Scope {target, generation}`. Allocate monotonic generations on select, disconnect and reconnect. A local backend retains its own lifetime independent of foreground changes. Use a separate selection revision for async UI reads. Never encode both identities into a thread string.
2. Extend `Endpoint` and `Socket` with a concrete relay variant. Return typed `HelloAuth::Session(value)` or `HelloAuth::VerifiedRelay` from connection setup. Only the latter omits the session field. Validate `AppInfo.protocolVersion` and `remoteClient == true` before enabling RPC. Never send a local token or create a local credential from a peer response.
3. In `Socket::send` encode the existing JSON text into records. In `Socket::next` deliver a complete authenticated text frame into the existing reply/event decoder. Preserve the optimized desktop path. Bound writes, do not block the renderer or hold a lock over send.
4. Reuse `Client::serve` routing, `PendingRequests`, subscription cleanup and `Command::Open` generations. Replace the command receiver parameter at this boundary with a small concrete enum for the existing local receiver and bounded relay receiver. Preserve local behavior. Reject a command at capacity with a visible busy state before assigning a delivery ID. For remote connections keep 32 pending RPCs and at most 32 queued commands, plus an aggregate byte budget. Never automatically carry queued mutations into a new socket.
5. Add `ScopedUpdate {scope, update}` around the remote mailbox. Check scope before coalescing deltas and again before applying the UI model. Never accept a remote `Update::Core`, local language change, OS notification instruction or host management update. Route peer metadata to the remote workspace only. On disconnect retain the local backend and cancel only that scope.
6. Restore workspace from a fresh authorized snapshot. Drop remote subscriptions on switch without closing the local host, exiting the app or terminating remote agent tasks. Explicit application exit still drains owned tasks through the existing shutdown path.

**State separation.** Store projects by `(hostKey, projectId)`, conversation state by `(hostKey, deviceId, threadId)`, and in-flight results by `(scope, requestId)`. UI page revision is independent of network generation. The same thread ID on A and B cannot share drafts, scroll position, unread flags, previews, search cache or subscription sets. Any local file launch, shell command, path canonicalization or WebView automation derived from a remote path is forbidden. File previews go through authenticated RPC only.

**Regression example.** Start a new chat on A and immediately switch to B. Both hosts return RPC ID 7 and both use thread ID `t1`. Route A's uncertain send to A's recovery record, reject its UI result, retain B's draft and perform no automatic submission. Switching back to A can recover its receipt. Check this before merging UI changes.

## 5. Mobile applications

### 5.1 Screens and actions

| Screen | Primary interaction | Loading, interruption and accessibility |
|---|---|---|
| Hosts | Add, rename locally, choose, disconnect, revoke self, forget | Show last verified time and locked, reconnecting or offline status in text. Never imply presence from a stored card |
| Pair | Scan or paste, check address, compare fingerprint | Handle permission denial, expired QR and host denial separately. Read comparison groups aloud with screen reader support |
| Project and thread list | Select machine, project, agent and thread. Start a conversation or page recent history | Show machine name persistently. Empty, offline and permission-denied states have different actions |
| Conversation | Scroll anchored timeline, new messages indicator, composer, send, queue display, stop and pending actions | Render immediately from authorized snapshot. Keep draft through network loss. Never substitute another machine automatically |
| Approval or question | Display machine, project, tool summary, requested permission and actual allowed choices | No preselected approval. Confirm target, lock after submit. Changed or unknown request disables answer |
| Review | Read permitted text, image or diff with explicit next page where supported | Host cap is visible. Larger data yields a clear error. Never save an attachment outside the app automatically |
| Device settings | Local lock preferences and self-revoke | Distinguish local forget from confirmed revocation. Explain how to revoke at host when offline |

Android uses a single activity, Compose navigation, a lifecycle-aware ViewModel and one reducer collecting the Rust stream. iOS uses SwiftUI NavigationStack, one observable session model and a main-actor UI reducer. Use system QR frameworks with no gallery upload. Adapt landscape and large fonts. List identity is the stable scoped item ID. Preserve viewport when prepending older items, keep new text below a stationary reader and collapse long tool output on demand. Treat code and Markdown as untrusted content. No inline scripts, local file links or automatic external network fetches.

### 5.2 Native library contract

One Rust runtime per process for mobile. A single supervisor owns the active connection. Use a generated UniFFI object with small records, typed errors and an async pull stream. The following is interface notation, not Rust implementation. No UI callback executes inside a lock or on an I/O worker.

```text
pair(offer, pendingKeyHandle) -> PairProgress
connect(cardId, unlockedKeyHandle) -> Session
Session.bootstrap() -> HostSummary
Session.projects() -> ProjectPage
Session.threads(projectId, cursor) -> ThreadPage
Session.open(threadId, viewRevision) -> ThreadSnapshot
Session.earlier(threadId, before, snapshotSeq) -> ItemPage
Session.start(projectId, agent, input, clientMessageId) -> Delivery
Session.send(threadId, input, clientMessageId) -> Delivery
Session.recover(attemptId) -> Delivery
Session.respond(threadId, requestId, incarnation, actionId, choice) -> Outcome
Session.interrupt(threadId, incarnation, turnId) -> Outcome
Session.preview(projectId, relativePath, kind) -> Preview
Session.nextBatch() -> EventBatch
Session.revokeSelf() -> Outcome
Session.close(reason) -> Closed
```

* A key handle is an ephemeral reference to a Rust-owned buffer after platform unseal. It is consumed once and never serialized. Wire-facing call arguments such as `cwd` come from an authorized project record. A phone never supplies an arbitrary local path or shell string.
* `pair` reports the comparison fingerprint and pending state before it awaits host confirmation. UI can cancel. `connect` returns only after verified Noise and hello. A caller can cancel the connect operation at any stage. One consumer may await `nextBatch`. The session lifetime ends on explicit close or dropping the last handle. All waiting calls complete with a terminal result. Do not create a new runtime per view.
* Expose immutable tagged values for text, code, tool progress, queue, status, approval and bounded preview. Preserve numeric sequence as u64 across Rust, Swift and Kotlin. Unknown display blocks render an unsupported-item placeholder. Unknown action kinds are disabled. Require matching binding build ID before loading the native library.
* Deliver `EventBatch {generation, firstSeq, lastSeq, changes}` per thread. Merge adjacent text deltas only for the same item, thread and generation with contiguous sequence. Keep every structural event in order. Flush before approval, terminal or error events. Use a maximum 16 ms batching window or 32 KiB of text, whichever arrives first. Large individual items travel as a bounded snapshot handle, never as thousands of UI callbacks.
* Keep at most 64 batches or 2 MiB queued changes. On overflow invalidate the current stream, issue one resync signal through a reserved state flag, cancel pending reads and obtain a new snapshot. Never silently skip an approval. At most one resync in flight. Repeated overflow enters a visible paused state. A blocked UI never produces an unbounded Rust-to-FFI queue.
* Map errors to `InvalidOffer`, `HostUnavailable`, `UntrustedKey`, `Locked`, `Busy`, `PermissionDenied`, `StaleView`, `DeliveryUnknown`, `UnsupportedVersion` and `TransportClosed`. Only transient transport errors reconnect. UI copy belongs to the platform app. Never pass raw network traces or agent errors with secrets through analytics.

### 5.3 Thread state and mutations

| RPC | Controller behavior | Failure semantics |
|---|---|---|
| `app.hello`, `app.presence` | Omit token for verified relay. Check remote flag. Presence describes the visible main session | Close on incompatible protocol. Never claim host-local status |
| `projects.list`, `threads.list`, `threads.open` | Request newest page, initially 40 items and deferred terminal output. Buffer arriving events until snapshot installs | If first buffered seq > snapshot seq + 1, reopen. Discard events already covered |
| `threads.items` | Send oldest ordinal as `before` and original `snapshotSeq`. Preserve anchor and deduplicate item IDs | On `history_changed` discard the page and reopen. Reject pages from stale view revisions |
| `threads.start`, `threads.send` | Persist an attempt before sending. Use one clientMessageId per user action | Recover by ID with `recoverOnly`. On uncertainty preserve draft and show check-history action |
| `threads.respond`, `threads.interrupt` | Bind to the observed live incarnation. Confirmation is an explicit action | Reject stale target, refresh pending state after uncertainty. Never automatically resend |
| `workspace.readFile`, `workspace.gitDiff` | Resolve selected project from host. Use main circuit or tested read lane | Reject path escape, oversize or outdated result. A view change cancels pending render |
| `remote.revokeDevice` | Own device only | If the link drops before ACK, show unconfirmed revocation and host instructions |

**Revision to the existing approval contract.** A reused request ID after an agent restarts must not allow a stale answer to reach a replacement session. The existing [respond request](../../../crates/arco-proto/src/rpc/threads.rs) carries thread ID, request ID and resolution. Introduce a random opaque `incarnation` per attached session and a distinct `actionId` per pending approval occurrence. Include them in the authorized snapshot and corresponding live changes. Use optional fields in the shared models for backward compatibility, mandatory on the relay path. Relay `threads.respond` requires both values, and `threads.interrupt` requires the current incarnation and an opaque turnId for the observed running turn. Issue a fresh turnId as each turn starts and invalidate it on stop, completion or replacement. The relay rejects an interrupt arriving after that turn has changed. Advertise `relayActionsV1` in hello. Fail closed for those actions without it. Direct clients keep their existing contract. Update Rust DTOs, generated TS bindings, existing Core session state, dispatch validation, Windows commands, mobile records, Web rendering, test fixtures and API documentation together.

Verify the guard under the same thread operation serialization that performs the existing pending check, immediately before calling the agent. Keep a versioned source of truth for currently pending actions, including approvals older than the loaded page. Return a bounded authorized `pendingActions` list on relay open or a paged continuation, with any missing action detail retrieved before approval. New pending or resolved events use that same ID. If the adapter cannot establish whether a prior answer was applied, mark the action uncertain until resolved or explicitly reconciled. Never promise exactly-once effects across an agent crash.

```mermaid
sequenceDiagram
    participant W as Windows
    participant A as Android
    participant H as Host Core
    participant I as iPhone
    H-->>W: Pending action 71 in incarnation X
    H-->>A: Pending action 71 in incarnation X
    A->>H: Respond to 71 in X
    H->>H: Lock operation, validate grant and current action
    H-->>A: Answer accepted
    W->>H: Delayed answer for 71 in X
    H-->>W: Already resolved, refresh
    I->>H: Reopen after suspension
    H-->>I: Snapshot without action 71
```

**Native attempt journal.** Apply the same journal semantics on Windows, Android and iOS. Web keeps the recovery record in memory only and warns before a reload with unresolved delivery. For a mutation create a random attempt ID and persist a bounded encrypted record before writing to the socket. Key by host key, device and clientMessageId. For `start` and `send` store the exact typed request needed by existing recovery, including transient user content only inside the encrypted record. Never store attachments or prompt text in logs. If the request cannot be journaled within the configured private storage limit, reject before transmission and preserve the draft. Proposed limit per app is 32 unresolved attempts or 8 MiB encrypted. Do not evict an unresolved entry for a new one. Mark accepted and remove sensitive body on confirmation. On restart reload records only after unlock and authentication to that same host. For other mutations retain only identifiers and uncertain status. If an outcome cannot be confirmed, provide explicit history inspection and local discard. Do not turn a discard into a send.

### 5.4 Mobile lifecycle and offline transitions

```mermaid
stateDiagram-v2
    [*] --> Locked
    Locked --> Idle: Unlock
    Idle --> Connecting: Choose trusted host
    Connecting --> Syncing: Verified hello
    Syncing --> Ready: Authorized snapshot installed
    Ready --> Offline: Network loss
    Offline --> Connecting: Foreground and retry
    Ready --> Suspended: Background
    Connecting --> Suspended: Background
    Syncing --> Suspended: Background
    Offline --> Suspended: Background
    Suspended --> Locked: Resume
    Ready --> Idle: Disconnect
    Connecting --> Idle: Cancel or untrusted
    Ready --> Locked: Lock or revoke
```

1. On Android process background or iOS scene background, immediately redact sensitive UI in app switcher, gate input, stop automatic retries and advance generation. Best-effort send hidden presence, close sockets and wipe unsealed working keys. Do not depend on a final callback or a successful write while backgrounded.
2. Never treat a transient camera permission sheet, screen rotation or view recreation as a request to submit, pair twice or destroy the job. Single session ownership sits above screens. An aborted pairing before confirmation requires a fresh QR unless grant recovery succeeds.
3. After process death reload secure cards and the attempt journal. Require unlock. Establish fresh IK, validate hello, refresh project and thread membership, reopen the visible thread and reconcile receipts. Restore drafts only for the same verified identity. Clear preview caches on memory pressure. Do not display stale approval actions while refreshing.
4. A Wi-Fi to cellular transition invalidates the old circuit. Coalesce network-change callbacks. One reconnect attempt per active client, with cancellation and jitter. A late successful handshake cannot replace a newer selection. Authentication mismatch blocks the card until explicit local action.
5. In foreground batch timeline changes and suspend recomputation for non-visible pages. On background no keepalive timer, jobs or periodic wake-up. Show a plain statement that approvals received while suspended appear on return.

## 6. Release boundary

Ship one tested protocol revision with a compatible Windows host/controller, Android package, iOS build and trusted browser bundle. A phone can connect to a machine without a browser installed on that machine. A controller link can never be used to administer the destination's own relay settings or traverse into another paired machine. Agent processes always remain on their owner host.

The [verification plan](release_validation.md) defines required device matrices, stress scenarios, failure injection and evidence. Protocol drafts must pass an independent cryptography and authorization review before public release. This document records a design self-review only.
