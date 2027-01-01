# Adaptive team workflows

Design for the native desktop, paired browser and host. The unit a user saves is a team with an explicit collaboration policy. A launch supplies a fresh task. The host enforces the route and owns the run. The coordinator proposes work within that route.

## User contract

Create a team from the workflow starters. Pick each role's agent, account, advertised settings and standing brief once. Give the team a name, inspect the generated route and save. A named team appears with the saved workflows. Launch it in any supported project with one new description. The chat launcher shows a default-on switch for up to six exchanges of conversation text (64 KiB). The team page launches without a source chat. Exclude attachments, tool output, reasoning and unsubmitted drafts.

Choose analysis (default), implementation or a saved custom graph for this run. Show the destination, effective agents, permission choices, original task, routing rules and retry limit before Run. A role's model may be overridden for this launch from that agent's supported choices. Never infer an account, copy a permission across providers or fall back to another model. Reopening a run uses its snapshot. Editing a team affects future launches.

A user asking to diagnose a double charge may get a transaction specialist, a test specialist and a synthesis. A user asking to fix the same defect may see no specialist, followed by an author, verification, independent review and human acceptance. The planner never grants permission to implement.

## Saved roles and execution

Use existing WorkflowStep identities, options, titles and prompts. Represent a team explicitly in the template contract. Its constrained route is validated by the host. Do not infer team status from translated titles, arbitrary text, or conventional step names alone. Offer editable responsibilities and model assignments and a bounded set of 1–6 specialists with team-local participation and pins. Internal edges follow the team policy, ordinary canvas graph editing remains available for ordinary templates.

1. Start only the coordinator. It receives the original task plus the permitted specialist IDs and responsibilities. It chooses roles, never authors instructions for another session. A different request selects a different subset of saved briefs. Give a direct answer outside the plan if no specialist is needed for analysis.
2. Parse only the last fenced `arco-plan` from a normally completed coordinator turn before truncation. Example: `{"specialists":["payment","tests"]}`. An empty array is valid. Require known specialist IDs exactly once each, no unknown fields, at most 16 KiB of JSON, and a nonblank direct answer for analysis with no specialists. Reject invalid or malformed plans as a whole. Pause with Continue for correction in the same session or stop. Never allow Decide/Approve to bypass a plan.
3. Merge eligible pinned roles into the selection. Include any missing pinned roles in the delegation proposal before seeking approval. Expand the graph exactly once in roster order before dispatch. Specialists receive their saved brief, shared original task and optional user-authored role supplement. Suppress the planner's raw answer on outgoing edges. No planner text or sibling supplements in a specialist's dispatch. Join once after all selected results. Team runs reject isolateParallel. Share the project path, including uncommitted changes. No automatic worktree creation.
4. Analysis with no selected role ends on the direct answer. Otherwise open a fresh synthesis session with the coordinator's account and resolved options and a separate synthesis brief. Show this on the launch card. Neither path needs acceptance. Implementation always runs a single author, verification and an independent review in different sessions, even when the planner selects nobody. Verification reports commands attempted, results and missing evidence. Only the reviewer issues the automated verdict. Include both author and verification reports as upstream results and the original task. Forward the reports under the [shared report budget](API.md#team-launch-policy) and label any omissions.
5. Review distinguishes pass, actionable revision and external blockage. Preserve existing pass/comments support. A blocked result pauses with its reason and Continue, no automatic retry and no consumed revision. Malformed results never authorize automatic completion. Revision goes back to the same author thread and invalidates verification and review. Recheck the prior findings and regressions from the fix. Default three automated send-backs, then existing limit controls. Pass leads to manual acceptance, which may return work to the author using a separate manual limit. Arco never commits, merges, pushes, releases or cleans up on acceptance. Tell agents not to commit and disclose that instructions cannot constrain a writable CLI.

## Protocol, storage and recovery

Optional consensus uses the coordinator's agent and access in the synthesis session.
The team default can be overridden for one launch. An adaptive or delegated launch can replace the pinned roster without changing the saved team. With discussion on, specialist limits can also be adjusted per launch. A later use of this template starts with its saved settings. With at least two reports,
it compares evidence at the analysis join or before coordinated implementation
or custom delivery. Affected specialists receive the unresolved objections
and the other reports. The coordinator waits for revisions before
reviewing again. Completed reports without objections stay in the join. Each
specialist has a separate automatic return limit. The first report costs no
return. A disagreement beyond the limit requires an explicit decision. The
provisional conclusion remains available. With consensus off the join is
unchanged.

The fixed routes below use the original empty graph format. [Custom mode](API.md#team-launch-policy) adds an independent graph of agent and human steps. A new custom draft enables coordination and starts with empty delivery. When coordination is enabled, the planner selects specialists or proposes assignments for approval. The saved roots wait for the selected reports and any discussion. When coordination is disabled or absent on a legacy graph, the saved roots start directly. Each step has its own revision limit. Team confirmation, delivery protection, versioned decisions and the child-tool restriction apply to all modes. Custom templates use a separate on-disk envelope so earlier hosts reject them.

Keep current template and run APIs. A saved team has empty steps and start, plus optional team data with the typed roles (reuse WorkflowStep values). An old core rejects the empty graph. A team start requires a distinct object variant in WorkflowTask, the template revision, explicit mode and a nonempty shared task. Reject kind changes on save, mismatched launch types, arbitrary edges, unsupported overrides and unknown role IDs server-side. No change to old template JSON, saved plain runs, regular starters, step supplements or ordinary chat. Generate browser bindings from Rust. Use existing step statuses. An executable run contains an ordinary nonempty template graph and separate run.team data with the immutable effective roster, mode and a write-once selection. Before selection the graph contains only the coordinator.

Core validates the workflow agent allowlist, actual session options and project. Reject a role carrying the child-session option and force Arco child tools disabled at launch. This does not constrain independent CLI features. Do not let implicit workflow defaults silently expand access. For coordinator, specialists, synthesis and review prefer the narrowest confirmed read or plan option unless explicitly configured. Chat launches default to the initiating conversation’s access ceiling, with an explicit selector for one run. A matching or narrower grant needs no additional checkbox. Saved role settings and unverified mappings retain the acknowledgement for unverified or potentially writable roles, including author and verifier. Display the effective access and distinguish a request for analysis from guaranteed file protection. Preserve explicit choices. Do not guess empty option lists or silently change accounts.

Keep parsing and graph changes inside the workflow state machine. Persist selection, effective settings, graph and step state atomically before applying effects. Effects execute through the existing workflow driver. A stale response, replayed completion, ambiguous delivery, stop or restart cannot dispatch twice. A stopped or paused run keeps its prior evidence. Resumption does not replan after selection. Respect session approval, interruption, archive and unread state.

Graph steps carry the agreed option values to preserve access choices even when older software reads the graph. Team starts use single submission without changing a session's ownership or marking it managed. Bound concurrent preview work, reuse identical reads and treat timeouts as unconfirmed.

## Confirmation and delivery details

Add read-only `workflows.previewTeam` to the workflow dispatch, with the same path authorization as start. Bind it to the saved revision, project, mode and model overrides. Return the effective role ID, agent/account, actual option values, access classification (read, asks, writable or unknown), and a note for a plan mode that may become writable. Include the potential synthesis session. Both clients render these values and require explicit confirmation for anything beyond known read-only. Bind the start request to the displayed preview and acknowledgement. Recompute on the host before starting, reject stale or partial confirmation, and store the agreed snapshot. Unknown method means the host needs an upgrade. Fail closed without an ordinary fallback.

Resolve against provider choices before ordinary full-access defaults. Use a read-only sandbox for Codex readers. Plan mode by itself never proves read-only access. A plan that may enter edit mode requires an explicit warning and confirmation. Tell non-author roles to answer directly without asking to transition to implementation. Author and verifier require confirmed settings too.

Check identity, options and model before every task-bearing write, including feedback and continuation. Use the existing guarded single-submission and submission-trace facilities, including adapter-level pre-write checks where available. Avoid inventing a parent or enabling child tools. Fail closed on mismatch. Never replay a potentially accepted request after authentication refresh. A definite failure before write may be retried explicitly. Ambiguous delivery requires reconciliation with native history or a stop. Test an expired login with a fake agent counting writes.

For a bad plan persist a labelled host correction in pending_message with the reason, allowed IDs and exact format. Continue sends that correction only. For a blocked review persist the blockage and reason. Resuming clears the blockage and reruns verification, then review, without touching the author or consuming a send-back. No new plan is accepted after graph expansion.

## Client and acceptance checks

Reuse existing editors, launch preview, timeline, step sessions and human decision controls. Make the team entry discoverable without drawing edges. Explain analysis vs implementation, how skipped roles are handled and why a run is waiting. Both clients display the same selected branches and run-local overrides. Handle long names, narrow windows, keyboard focus, stale templates and draft isolation. Localize new UI strings.

Test parsing limits, an empty plan, one and multiple selections, invalid or unavailable assignments, denied options, invalid mode, old template round trips, stale updates, independent launches of one team, plan privacy, parallel join, blocked review, bounded revision, invalidated verification, acceptance, stop and restart. Exercise actual messages and session identities with fake agents. Run protocol generation, affected core and native tests, Web checks and build, inspect native frames and the browser flow, and verify the Windows artifact. Exclude real account stores, live paid prompts and release actions.

## Results, acceptance and recovery

Preserve existing step kind, status and remedy enum values for legacy list readers. Bind previews to the team ID as well as its revision. Check the client request generation even after switching back to the same team. Test duplicate specialist IDs and A to B to A preview races.

Record the analysis result step in run.team. Use the synthesis, or the coordinator when nobody was selected. Both clients open that step on completion and label it as the result. Recompute the displayed branches when a plan expands. Team editors and lists use the roster even though the saved graph is empty. Start on the shared task. Clear the acknowledgement on project, mode, roster revision or model changes and ignore stale preview responses.

Author, verification and review all precede the acceptance step. Both clients show their three reports beside Approve and Send back, and state that approval does not commit. Acceptance is a product gate. It cannot prevent programs running as the user from acting independently. When Computer Use is on, team members can access the host desktop without an initial prompt.

Mark unknown delivery in run.team, including a start interrupted by restart before its session was linked. Continue refuses a retry unless an optional `notDelivered` flag in WorkflowStepParams confirms that the user checked the agent's history and found no submission. Otherwise stop the run. Never mark an unconfirmed start as successful. Retain the exact pending message, including later review feedback, until confirmed delivery so an explicitly authorized retry sends the same text.

A later message still queued at restart is also unknown delivery. Test a crash after writing review feedback but before recording delivery. Even with a linked thread and retained text, resumption must not replay that message without notDelivered.

An explicit user change in an Arco step session, including approval to leave plan mode, updates that step's effective settings once the agent confirms the change. Preserve the initial roster snapshot. Other differences pause before writing and show the setting, agreed value and current value. Continue checks again. Arco child tools remain disabled.

Test missing, stale and partial confirmation, an old host without previewTeam, settings drift before first and later writes, explicit changes, failed expansion persistence dispatching nobody, restarts during and after expansion, unknown first delivery, persisted plan correction, analysis never starting implementation roles, child tools off on resume, an unavailable unselected role, legacy rejection of a team, preventing legacy overwrite, and late branch visibility in both clients. Update docs/API.md, docs/ARCHITECTURE.md and SECURITY.md.
