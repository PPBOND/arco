# Arco Relay v1 · Verification, performance and delivery

**Revision 2.** Applies to the [relay design](arco_relay_analysis.md) and [native client contract](native_clients.md). This is a proposed acceptance plan. No application builds, device results or service performance are claimed.

## 1. What counts as done

A successful relay echo test proves only transport. The release requires a single compatible artifact set running the following journey. Use isolated workspaces and mock agents with deterministic output. No real accounts, subscription calls or production credentials.

| Step | Input | Evidence needed |
|---|---|---|
| 1 | Clean Linux server and Windows host A behind NAT | One outbound host control, no public port on A, no route before opt-in |
| 2 | Windows B, Android phone, iPhone and trusted Web browser individually pair with A | Four distinct grants and four authenticated main sessions. Host-only actions rejected from each |
| 3 | B starts a turn remotely with a local turn already running on B | Exactly one mock agent invocation on A. B's local invocation, draft and window remain intact |
| 4 | Phone opens the same thread, disconnects mid-stream, resumes on cellular | Reopened timeline matches host item IDs, sequence and queue. No duplicate send |
| 5 | A emits approval X. Two controllers respond near simultaneously | One accepted answer in healthy case. Loser refreshes. Repeat after host reattach and reused request ID, expect both stale answers rejected |
| 6 | iPhone requests a large preview while Windows types and Android receives a second approval | Render timings and response IDs per device. No unrelated message starvation |
| 7 | A revokes Android while data is being sent. iPhone switches from A to C | No newly admitted Android operation. Other grants survive. No A items in C's view |
| 8 | Restart relay, then host separately | Relay loses only routing state. Verified cards reconnect without pairing. Lost host receipts become uncertain |
| 9 | B returns to local view and exits remote mode | Local task still available. Remote circuit reclaimed, host agent unaffected |

Four live main sessions per host is the small-profile starting cap. In a full slot situation a reconnect must not displace another verified device merely by claiming its identity. Reserve pending/handshake capacity separately, replace an old circuit only after mutual authentication for that same device and an explicit takeover decision or a proved dead transport. Count old and new sockets until each closes. Distinct installations use distinct grants.

### 1.1 Proposed support floor and build outputs

| Surface | Minimum test targets | Build and inspection |
|---|---|---|
| Host and controller | Windows 11 x64, two independent profiles or machines, one high-DPI display | Existing CPUI workspace and SDK path, separate lockfile. Run host+controller, controller only and local only |
| Android | API 28 and current supported target, arm64 phone, emulator for deterministic tests | Kotlin + Compose, release Rust Android library, generated Kotlin bindings, installable test APK. Verify native library alignment, shrinker keep rules and packaged ABI on device |
| iOS | iOS 16 and current supported target, arm64 iPhone, simulator for deterministic tests | SwiftUI, static Rust library in XCFramework with device and simulator slices, generated Swift bindings. macOS/Xcode, provisioning and device signing required for real hardware |
| Web | Current Edge and Chrome, Safari on iPhone | Trusted HTTPS origin, WASM load and CSP check, verify direct mode remains functional |
| Relay | Linux x86-64 and arm64 | Same locked Rust sources, non-root single binary and minimal container. Run lifecycle and TLS tests on both |

These are design assumptions pending target inventory. Toolchain versions, actual devices and Apple signing availability are unverified. Emulator coverage cannot replace a physical suspend, biometric/lock, cellular or low-memory check. Build artifacts and signing remain separate from publication. Maintain one version manifest linking server, channel, host, clients, generated bindings and compatible schema hashes.

### 1.2 Compatibility and rollback

* Pin `arco.relay.v3` independently of Arco RPC version. Reject invalid WS negotiation before processing any RPC. Require the existing Core protocol version at hello, then check remote identity and `relayActionsV1`. The relay has no knowledge of agent features.
* Keep an explicit support matrix. Test current host with current and prior clients where a prior compatible build exists, older host with new client, unknown enum payloads, and missing capability. Disable unsupported mutations and explain the update needed. Never convert missing guards to permissive defaults.
* Store relay grants outside the direct-session token set. Version them, reject unsupported versions and prevent silent rollback to an older grant file. Use a separate owner-only file when older Core writers may drop new fields. A rollback to a pre-relay binary leaves relay disabled. Keep the operator rollback path documented and locally accessible.
* Upgrade in an isolated deployment with fixture grants and a long-running mock task. Drop the matching service during each handshake state and after confirmation. Revert individual components before rolling back the full set. Retain only anonymized evidence.

## 2. Contract fixtures and failure tests

Maintain a shared fixture directory with deterministic synthetic inputs and expected decoded fields. Include a manifest specifying byte order, canonicalization, suite name, prologue, expected handshake hash and ciphertext from a vetted independent Noise test implementation. Never commit a real key. Use explicit test RNG injection only in test targets. Production must fail if secure randomness is unavailable.

| Case | Procedure | Pass condition |
|---|---|---|
| P01 | Decode native invitation in Kotlin, Swift, CPUI and Web, then mutate length, origin, version and expiry | Identical validated fields or same classified rejection. No sensitive fragment in logs |
| P02 | IKpsk1 with wrong host pin, wrong PSK, stale invitation and two simultaneous claims | No grant on invalid handshake. One claim at most. User approval and durable commit required |
| P03 | Lose paired ACK after grant write, force process kill and unlock | Same key recovers the existing device, no duplicate grant or forgotten trust decision |
| P04 | Restart host while action is visible. Reuse thread and request ID with a new incarnation | Old action refused even if resolution is syntactically valid |
| P05 | Race revoke with handshake, dispatch, send flush and file read | No protected work admitted after the fence. In-flight limitations explicitly logged in test result |
| P06 | Kill relay after host accepts send and before response reaches controller | Only recovery query emitted. Replacing host storage cannot trigger resend |
| P07 | Two peers share RPC numeric ID, thread ID and title. Reorder old packets on switch | Wrong-target events, previews and drafts never appear, including a single rendered frame |
| P08 | Fragment boundaries, over-limit declaration, wrong order, invalid UTF-8, duplicate fragments | Same rejection before business parsing on Windows, Android, iOS and Web. Reservation returns to zero |
| P09 | Suspend app while approval and text batches arrive. Resume after host changes account or visibility | No stale prompt or action. Fresh verified visibility wins |
| P10 | Android lock invalidation, iOS locked Keychain, broken DPAPI profile, app reinstall and backup restore | Locked state and explicit recovery. No automatic trust substitution |
| P11 | Slow UI consumer, queue overflow, dropped sequence, concurrent older-page request | One resync at a time, visible warning for persistent overload, no missing action silently ignored |
| P12 | Host slot full, expired match, stuck write, abandoned client and late cleanup | New valid host generation survives. All permits and sockets eventually released |
| P13 | Trigger each forbidden method with fabricated UI state on main and read circuits | Core denies operation and filtered event replay. No reliance on hidden buttons |
| P14 | Interrupt, rename profile, change network and cancel during a pending QR or TLS prompt | Single owner of state transition, no resurrected selection, no retry loop on blocked trust |
| P15 | App upgrade with pending attempts, incompatible generated binding and offline revoke | No crash, plaintext cache or false revocation success. Clear operator action |

### 2.1 Additional native budgets

These are initial validation settings. They constrain data outside the relay. Measure total memory, including parsed values, TLS, language runtime, renderer and retained snapshots.

| Resource | Initial bound | Overflow |
|---|---:|---|
| Remote commands waiting for dispatch | 32 and 2 MiB encoded per foreground scope | Reject before writing. A large operation requires explicit admission under the existing logical cap |
| Pending main RPC | 32 including 4 places reserved for interactive actions by the controller | Delay speculative requests, never replay mutations |
| Mobile timeline | 40 items initially, 3 recent pages or 8 MiB serialized history, whichever comes first | Evict nonvisible clean pages. Keep draft, viewport anchor, pending actions and their current guards separately |
| Mobile native event batches | 64 or 2 MiB | Cancel and resync once. Never drop a structural event silently |
| CPU-heavy previews | One decode per foreground client, proposal of 16 megapixel source cap and 2 megapixel display surface | Read dimensions first, downsample before full allocation or show metadata only. Cancel stale decodes |
| Preview cache | 16 MiB decoded per foreground app, no persistent files by default | Drop oldest unpinned surface on memory pressure |
| Local uncertain attempts | 32 or 8 MiB encrypted | Stop admitting new journaled sends. Prompt for explicit review |

A 4 MiB raster can expand far beyond 4 MiB when decoded. A 2 megapixel RGBA display buffer alone needs about 7.63 MiB. A 40-item page is a count limit and gives no byte guarantee. Require a host-side serialized read budget, smaller pages, deferred terminal output and a bounded oversize-item representation. If one item alone exceeds the bridge or app budget, return a visible truncation marker with safe detail action where supported. Never truncate a prompt or permission request silently. An unrenderable authorization request must be answered locally.

## 3. Measurement protocol

Keep [B0 and B1](arco_relay_analysis.md) identical outside the lazy read circuit. Freeze the bundle, relay binary settings, host build, circuit suite, project fixture, layout and traffic seed. Compare on the same machine, phone, battery state and thermal envelope. Do not average across platforms. S1 and S2 remain the only initial performance scenarios. Failures in the device suite are correctness findings, not extra benchmark permutations.

### 3.1 Measurement points

| Measurement | Start and stop in one clock domain | Interpretation |
|---|---|---|
| Host handling | RPC dispatched → result ready | Agent mock cost separately from relay |
| Relay residence | Complete encrypted message read → destination flush returns | Includes sink wait. Excludes downstream receive or visible display |
| Channel opening | Controller starts dial → validated hello | Report DNS, TLS, wait-for-host and Noise timing separately |
| Visible operation | Scheduled tap or keyboard action → first rendered response in same app | Use CPUI frame completion, Android frame timeline and iOS signposts correlated with display. Label render-submit proxies separately |
| Continuous stream | Host synthetic sequence through visible client → test-only return acknowledgement measured at origin | Includes reverse path. Never call this one-way latency |
| Battery and memory | App foreground stream, then background suspension | Record Android PSS, iOS physical footprint and Windows private bytes separately. No polling while suspended |

**Fixed workload mapping.** Use the 16-controller synthetic fixture. Replace one generator with the physical client under test while keeping total sessions, rates and wire payloads unchanged. Make it one of the four large readers in S2, inject the same synthetic approval sequence into the existing event budget and verify visible completion. Run B0 and B1 with that same physical controller. Count connection failures and all missed deadlines separately. Preserve per-platform distributions.

**Sample quality.** One physical controller at one interactive request per second yields only 180 samples in a 180 s run, and fewer during previews. That is weak evidence for p99. Use the automation harness to schedule ten visible synthetic interactions per second on the measured controller during both builds, replacing existing updates with smaller probes and matching replies within the same per-second application-byte budget. Record exact message counts separately because request direction changes. Keep the other 15 generators identical. Mark this device variant explicitly and never compare it to unmodified synthetic totals. Collect at least 1,000 visible samples per build per platform under the relevant load interval, extending paired measurement duration symmetrically if needed. Report exact sample count and slowest observations. No extra traffic on production sessions.

**Native performance gates.** At 60 Hz, visible UI work should fit a 16.7 ms frame budget. Target p95 frame duration ≤ 16.7 ms and p99 ≤ 33.3 ms during steady streaming on the declared reference phones. Require no UI stalls over 250 ms from decode or queue draining. The main design's 250 ms S2 interaction threshold still applies. Record event-to-FFI batch time, queue depth and paint time so a slow phone cannot be mistaken for a slow relay.

**Released configuration.** Use B0 if it passes and B1 lacks a robust benefit. Enable B1 only if it meets the main design gates on each supported surface and there is no new data isolation or lifecycle failure. When performance differs, report the limiting stage and keep the simpler passing default. Failure of both is an open engineering issue, never a rationale for dropping a required client.

### 3.2 Server performance and cost controls

After the baseline passes, measure saturation separately from the shaped network. On one dedicated physical core use release binaries, a local high-bandwidth link, fixed TLS and the same S1 message mix. Increase offered message rate at fixed connections in bounded steps, stop at missed latency or errors and report peak sustained useful bytes/s, messages/s, CPU per record, context switches and memory. Repeat with the exact same host configuration when evaluating a candidate. If the lab cannot saturate the service, report a measured lower bound.

Do not add a buffer pool merely to reduce allocations in the benchmark. For each additional optimization record profile share, theoretical end-to-end ceiling, change in queue memory, cancellation and maintenance cost. A relay path consuming 3% of end-to-end latency can improve that latency by at most 3% even if removed. Fix the actual dominant stage first. Avoid batching interactive messages solely to improve peak byte throughput.

## 4. Work breakdown and critical path

These are broad person-day estimates for one team familiar with the stacks, with access to the required build hosts and devices. Include local feature tests. Exclude store review, external security assessment, operating a public service and user support. Earlier Web-only estimates do not cover this scope.

| Work package | Person-days | Exit evidence |
|---|---:|---|
| Compile shared Rust and generated bindings, prove first end-to-end native call | 4–7 | All target toolchains, fixed vectors and one denied operation |
| Relay admission, forwarding, limits, packaging and drain | 5–9 | Lifecycle races, bounded memory and reproducible artifacts |
| Shared secure channel and native connection supervisor | 6–11 | Handshake interoperability, timeouts, cancellation and key recovery |
| Host grants, Core policy, incarnation checks and history limits | 6–10 | Per-principal authorization matrix and durable revoke |
| Windows CPUI control and coexistence | 6–11 | Host switch and local work isolation on two machines |
| Mobile reducer, receipt journal and typed bindings | 6–10 | Shared state fixtures and overload behavior |
| Android screens, vault, lifecycle and packaging | 8–14 | Install and interact on real hardware |
| iOS screens, vault, lifecycle and packaging | 8–14 | Signed device build and background tests |
| Web integration and direct-mode regression | 4–8 | Trusted origin, WASM and session isolation |
| Cross-client tests, performance evidence and fixes | 7–13 | Acceptance story, failure matrix, soak and rollback |
| **Planning range** | **60–107** | **One release with all required clients** |

Early uncertainty is concentrated in native cross-builds, secure key access, pending action identity, large-history rendering and the number of agent-specific UI states. Re-estimate after the first vertical slice. Person-days are effort estimates, not calendar duration or a delivery promise.

```mermaid
flowchart TD
    A["Protocol, fixtures and target builds"] --> B["One secure call on each native client and Web"]
    B --> C["Relay and host policy"]
    B --> D["Windows CPUI"]
    B --> E["Shared mobile controller"]
    E --> F["Android"]
    E --> G["iOS"]
    B --> H["Web"]
    C --> J["Integrated four-client test"]
    D --> J
    F --> J
    G --> J
    H --> J
    J --> K["Performance, soak, rollback and security review"]
```

### 4.1 Self-review and remaining uncertainties

| Concern | Decision in this design | What remains unverified |
|---|---|---|
| Prior draft deferred native support | All three native clients are release gates, Web remains compatible | Actual Windows source split may move before implementation |
| Shared Rust over a language bridge | Keep protocol and state owner in Rust, typed pull stream, native views | UniFFI cancellation, app size, generated code and platform toolchain compatibility |
| App suspended while waiting for approval | Reconcile on foreground. No background delivery guarantee | Whether product needs OS push in a later release |
| Simultaneous approval and session replacement | Per-action and per-incarnation guards in Core | Required adapter-specific pending event coverage |
| Readable code versus maximum throughput | Concrete Rust modules, bounded queues, no speculative transport scheduler | Actual bottleneck under fixed conditions |
| Operational authorization | Design and test definition only | Device signing, deployment, publication and implementation require separate work |

Final acceptance requires versioned logs of synthetic tests, checksums, anonymized raw samples, build manifests, actual device models, known failures and a documented rollback rehearsal. No benchmark, device result or publication is implied by this plan.
