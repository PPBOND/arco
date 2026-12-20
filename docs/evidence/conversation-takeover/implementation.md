# Implementation history

This records the initial candidate reviewed in C1. See the [C1 response](c1-response.md) for subsequent changes and remaining limitations.

The initial worktree is based on d47a1dc2852aa2d6fee03e96546c2f3b40294087. Changes remain uncommitted. The approved D4 text had SHA-256 95c15116c8ff9864769bf762388d860965034dc74dfeb2c3e7bf2c5a6e816532. The [implementation amendments](../../conversation-takeover.md#implementation-amendments-after-d5) were appended before coding. [Design reviews](design-review.md) and [implementation reviews](code-review.md) use independent counters.

## Source coverage

* [Core routing and accounting](../../../crates/arco-core/src/conversation.rs) uses a separate local SQLite ledger with unique membership and receipts, a per-route dispatch index, native target reuse, handoff coverage, segments, cumulative high-water counters and transactional model and conversation admission.
* [Thread controls](../../../crates/arco-core/src/sessions.rs) serialize model and prompt mutation, preserve the existing approval path and signal stop to waiting takeovers. The native adapters preflight blocks through their own encoders. The caller explicitly approves transfer of editable text.
* [Wire types](../../../crates/arco-proto/src/conversation.rs), [method descriptions](../../API.md#11-desktop-conversation-methods), [CPUI selection and preview](../../../apps/windows-cpui/src/completions.rs) and [send handling](../../../apps/windows-cpui/src/application.rs) implement a subset of the proposed extension. The chart button reads usage and segment history on demand. The [C4 response](c4-response.md) supersedes this initial snapshot. Each native transcript remains owned by its provider.
* The root manifest, desktop manifest, Tauri metadata, web package metadata and both lockfiles identify Arco 1.1.0. No browser business logic or release actions were added.

## Checks on Windows

PowerShell 7.7.1 from the registered WindowsApps executable. The conventional Program Files location was absent. Verified the branch, baseline and design hash. Traced composer temporary ownership through draft restoration and delayed approval dispatch until after restoration. Checked the seven desktop-only RPC arms against the catalogue, local document links and both lockfiles (12 root and 10 standalone Arco packages). Rustfmt check covered 12 workspace and four standalone Rust files. Git whitespace checks cover the tracked diff and a disposable index containing new source and project documentation.

## NAS access blocker

2026-12-12 UTC. Repeated ordered key-only SSH checks of the four configured NAS endpoints. TCP opened but the remote closed before the SSH banner and key exchange, or the banner timed out. The relay itself answered the read-only diagnostic. No build host, worktree, capacity, SMT topology, CPU mask or toolchain could be verified. No checkout was modified remotely. The latest remote-vm skill digest checked was [private digest]. NAS only was required. No jobs were launched on Windows or the VPS.

No compilation, Rust tests, CPUI frame capture, native provider traffic, browser execution or comparative measurements ran. The format pass checks syntax, not types or linkage. There are no latency, memory or token performance claims.

## Verification still required

Read the latest remote-vm instructions again before each remote build, test and comparison. Recheck occupancy, shared memory and worktree ownership. Use an isolated test home. Start with the protocol and focused routing tests, then exercise the adapter features and separately resolved desktop workspace following the [Windows guide](../../../apps/windows-cpui/README.md). Execute Windows binaries on Windows.

* The initial uncompiled Rust cases target route restart and A→B→A membership, UTF-8 and privacy exclusions, ACP merged prefixes, cumulative event regression, atomic competing model reservations, a fake session gate and stop, stale model results and mention boundaries. These are unexecuted cases.
* The ignored bounded_handoff_profile measures local selection only. Capture the d47a1dc baseline and candidate under matching release settings on the same sampled physical cores, retaining both SMT sibling loads and effective affinity masks. Record switch and first-message overhead, peak RSS and additional tokens separately from provider wall time. Include a large native store and real CPUI navigation.
* The review should check cases beyond the current implementation. The UI exposes a segment browser plus the active native view. A reservation waiting for an idle turn is in memory. The draft journal can recover an unconfirmed request but cannot reconstruct the complete proposed durable queue. The initial ledger recorded local writes and queue custody as accepted, without proof of provider receipt. Adapter-specific late delivery proofs and provisional history visibility still need work.
* Current coverage uses native item ordinals and approved prefix digests. Reader-specific rewrites, fork provenance, durable exclusion labels and multi-hop transfer grants are incomplete. The bounded handoff uses local excerpts and tool statuses. It cannot reliably reconstruct every historical decision from omitted content.
* The original accounting incorrectly treated ACP per-turn counts and Claude process and transcript totals as lifetime counters. It sampled at admission or inspection. Multiple turns between samples, reset detection, split cache creation, unknown provider scope and partial counters need reconciliation. The reservation uses a fixed three-request fallback. It does not implement adaptive per-model request percentiles or a hard provider cap. A new native start is outside managed accounting until enrollment.
