import type { ServerEvent } from "~/api/bindings/ServerEvent";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { WorkflowTeam } from "~/api/bindings/WorkflowTeam";
import type { WorkflowTeamMember } from "~/api/bindings/WorkflowTeamMember";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import type { WorkflowTeamPreview } from "~/api/bindings/WorkflowTeamPreview";
import { MAX_SEND_BACK_LIMIT, type Params, type Result, RpcFailure } from "~/api/protocol";
import { TEAM, teamRoute, reviewUsed } from "~/components/workflow/team";

/** What the workflow mock needs from the mock core. */
export interface MockHost {
  emit(event: ServerEvent): void;
  /** Starts a mock session for a step, listed under its run like the core does, and returns its id. */
  startThread(agentId: string, cwd: string, text: string, options: WorkflowStep["options"], link: { runId: string; stepId: string; title: string }): string;
}

const TICK_MS = 1400;

function step(id: string, title: string, next: string[], extra: Partial<WorkflowStep> = {}): WorkflowStep {
  return {
    id,
    title,
    kind: "agent",
    prompt: `${title}: follow the plan and report what changed.`,
    agentId: "codex",
    options: { model: "gpt-6.3-astra", reasoning_effort: "high" },
    next,
    sendBack: [],
    sendBackLimit: 3,
    carryFeedback: true,
    x: 0,
    y: 0,
    ...extra,
  };
}

const demo: WorkflowTemplate = {
  id: "wf-demo",
  name: "Design → build → review",
  start: [],
  updatedAt: Date.now(),
  steps: [
    step("design", "Design", ["code", "proto"], { agentId: "claude", options: { model: "opus" } }),
    step("code", "Core code and tests", ["review"]),
    step("proto", "Protocol and types", ["review"]),
    step("review", "Cross review", ["accept"], { sendBack: ["code", "proto"] }),
    step("accept", "Final confirmation", [], { kind: "human", agentId: null, options: {}, prompt: "Merge it?" }),
  ],
};

function role(id: string, title: string, prompt: string, agentId: string | null, extra: Partial<WorkflowStep> = {}): WorkflowStep {
  return step(id, title, [], { prompt, agentId, options: agentId ? { model: agentId === "claude" ? "opus" : "gpt-6.3-astra" } : {}, ...extra });
}

/** A saved team: the graph is empty, the host derives it from the roles for each run. */
const team: WorkflowTemplate = {
  id: "wf-team",
  name: "Payment incident team",
  start: [],
  steps: [],
  updatedAt: Date.now(),
  team: {
    coordinator: role(TEAM.coordinator, "Coordinator", "Read the task and choose which specialists help. Answer directly when none is needed.", "claude"),
    specialists: [
      role("ledger", "Transaction specialist", "Trace the charge through the ledger, retries and idempotency keys.", "codex"),
      role("tests", "Test specialist", "Find the tests that cover payments, the gaps and a reproduction.", "codex"),
      role("docs", "Support history", "Check refunds and support notes for the same customer.", "claude"),
    ],
    synthesis: role(TEAM.synthesis, "Synthesis", "Combine the reports into one answer with evidence and open questions.", null),
    author: role(TEAM.author, "Author", "Make the change with the smallest correct diff and summarize it.", "codex"),
    verifier: role(TEAM.verifier, "Verification", "Run the relevant checks and report commands, results and missing evidence.", "codex"),
    reviewer: role(TEAM.reviewer, "Independent review", "Review the change and both reports independently.", "claude"),
    acceptance: role(TEAM.acceptance, "Your acceptance", "Check the reports and the working tree. Approving does not commit.", null, { kind: "human", sendBackLimit: 2 }),
  },
};

const custom: WorkflowTemplate = {
  ...team, id: "wf-custom", name: "Investigation and sign-off", team: { ...team.team!, custom: true },
  steps: [
    step("investigate", "Investigate", ["gate"]),
    step("gate", "Sign off", [], { kind: "human", agentId: null, options: {}, prompt: "Accept the findings?", sendBack: ["investigate"] }),
  ],
};

/** The graph the host builds once the coordinator selected `chosen`. */
function expand(saved: WorkflowTeam, mode: WorkflowTeamMode, chosen: string[], team?: WorkflowRun["team"]): WorkflowStep[] {
  if (mode === "analysis" && !chosen.length) return [{ ...saved.coordinator, next: [] }];
  const steps = teamRoute({ ...saved, specialists: saved.specialists.filter((s) => chosen.includes(s.id)) }, mode);
  const review = team?.policy?.review;
  if (team && typeof review === "object" && "dimensions" in review) {
    const reviewer = team.members.find((m) => m.role === "reviewer")!;
    const at = steps.findIndex((s) => s.id === TEAM.reviewer);
    for (let i = 1; i < review.dimensions.length; i++) {
      let id = "review-topic-" + i;
      while (team.members.some((m) => m.roleId === id)) id += "_";
      const title = reviewer.title + " · " + i;
      team.members.push({ ...reviewer, roleId:id, title });
      steps[at+i-2]!.next = [id];
      steps.splice(at+i-1, 0, {...steps[at+i-1]!, id, title, next:[TEAM.reviewer]});
    }
  }
  return steps;
}

/** Codex readers get a read-only sandbox; Claude's plan mode only asks before it edits. */
function members(saved: WorkflowTeam, mode: WorkflowTeamMode, models: Record<string, string>): WorkflowTeamMember[] {
  const all: [WorkflowTeamMember["role"], WorkflowStep][] = [
    ["coordinator", saved.coordinator],
    ...saved.specialists.map((s) => ["specialist", s] as [WorkflowTeamMember["role"], WorkflowStep]),
    ...(mode === "analysis"
      ? [["synthesis", saved.synthesis] as [WorkflowTeamMember["role"], WorkflowStep]]
      : ([["author", saved.author], ["verifier", saved.verifier], ["reviewer", saved.reviewer], ["acceptance", saved.acceptance]] as [WorkflowTeamMember["role"], WorkflowStep][])),
  ];
  return all.map(([kind, def]) => {
    const agentId = kind === "synthesis" ? saved.coordinator.agentId : kind === "acceptance" ? null : def.agentId;
    const source = kind === "synthesis" ? saved.coordinator : def;
    const writer = kind === "author" || kind === "verifier";
    const claude = agentId === "claude";
    const access = !agentId ? "read" : writer ? "writable" : claude ? "asks" : "read";
    const model = Object.hasOwn(models, def.id) ? models[def.id] : Object.hasOwn(models, source.id) ? models[source.id] : undefined;
    const options: Record<string, string> = { ...source.options, ...(model ? { model } : {}) };
    if (agentId && !writer) Object.assign(options, claude ? { mode: "plan" } : { permissions: ":read-only", approvalPolicy: "never" });
    if (writer) Object.assign(options, { permissions: ":workspace", approvalPolicy: "on-request" });
    return {
      roleId: def.id, role: kind, title: def.title, agentId, account: agentId ? "dev@example.com" : null, options, access,
      planNote: claude && !writer, needsConfirmation: !!agentId && (access !== "read" || writer || claude),
      conditional: kind === "specialist" || kind === "synthesis",
    } satisfies WorkflowTeamMember;
  });
}

const DAY = 86_400_000;

/** Settled team runs for the browser mock and its screenshots. */
function seededRuns(now: number): WorkflowRun[] {
  const saved = team.team!;
  const state = (stepId: string, status: WorkflowRun["steps"][number]["status"], result: string | null, extra: Partial<WorkflowRun["steps"][number]> = {}) =>
    ({ stepId, status, threadId: null, cwd: null, rounds: status === "pending" ? 0 : 1, sentBack: 0, sendBackUsed: 0, feedback: [], result, ...extra });
  const runTeam = (mode: WorkflowTeamMode, selection: string[] | undefined, extra: Partial<NonNullable<WorkflowRun["team"]>> = {}) => ({
    mode, members: members(saved, mode, {}), preview: "seeded", selection, settings: {}, unknownDelivery: [], queued: [], truncated: [], drift: [], sendBackNotes: [], assignments: [], passedReviews: 0, reviewRecords: [], ...extra,
  });
  const reviewNote = (comments: string[]) => ({ fromStep: "review", toStep: "author", round: 1, comments, manual: false });
  const base = (id: string, at: number, mode: WorkflowTeamMode, selection: string[] | undefined, task: string) => ({
    // Fixed IDs keep the screenshot routes stable: /w/run/1767225600000-team-accept and so on.
    id: `1767225600000-${id}`, cwd: "C:/Users/dev/payments", task, sendBacks: {}, attention: [], archived: false, createdAt: at, updatedAt: at,
    template: { ...structuredClone(team), steps: selection ? expand(saved, mode, selection) : [{ ...saved.coordinator, next: [] }] },
  });
  const analysis: WorkflowRun = {
    ...base("team-analysis", now - DAY, "analysis", ["ledger", "tests"], "Why was order 4471 charged twice on 12 December?"),
    status: "done",
    steps: [
      state("coordinator", "done", "The ledger and the tests explain this; support history adds nothing."),
      state("ledger", "done", "The gateway timed out after capturing. The retry reused no idempotency key, so the capture ran twice (payments/capture.rs:88)."),
      state("tests", "done", "No test covers a timeout after capture. tests/capture_retry.rs reproduces it in 3 lines."),
      state("synthesis", "done", "**Cause.** A retry after a gateway timeout captured the payment again because the retry had no idempotency key.\n\n**Evidence.** payments/capture.rs:88 and a reproduction in tests/capture_retry.rs.\n\n**Open question.** Whether other gateways retry the same way."),
    ],
    team: runTeam("analysis", ["ledger", "tests"], { resultStep: "synthesis" }),
  };
  const accept: WorkflowRun = {
    ...base("team-accept", now - 3_600_000, "implementation", ["ledger"], "修复订单在网关超时后被重复扣款的问题，并补上回归测试"),
    status: "needs_attention",
    sendBacks: { "review>author": 1 },
    steps: [
      state("coordinator", "done", "Only the transaction specialist is needed."),
      state("ledger", "done", "Retries call capture() without the order's idempotency key."),
      state("author", "done", "Pass the order's idempotency key on every capture retry and add a regression test for a timeout after capture.", { rounds: 2, sentBack: 1 }),
      state("verify", "done", "cargo test -p payments: 84 passed.\ncargo test --test capture_retry: passed.\nNot run: the sandbox gateway integration suite (no credentials).", { rounds: 2 }),
      state("review", "done", "Rechecked the earlier finding: the retry now reuses the key. No regressions found.\n```arco-review\n{\"pass\": true, \"comments\": []}\n```", { rounds: 2, sendBackUsed: 1 }),
      state("accept", "awaiting_decision", null, { rounds: 0 }),
    ],
    team: runTeam("implementation", ["ledger"], { sendBackNotes: [reviewNote(["Retries after a timeout still capture without the key."])] }),
  };
  const planning: WorkflowRun = {
    ...base("team-plan", now - 600_000, "analysis", undefined, "Which customers were affected by the duplicate captures last week?"),
    status: "running",
    steps: [state("coordinator", "running", null)],
    team: runTeam("analysis", undefined),
  };
  const unknown: WorkflowRun = {
    ...base("team-unknown", now - 300_000, "implementation", [], "Rename the retry setting to captureRetryLimit"),
    status: "needs_attention",
    attention: [{ stepId: "author", reason: "Arco cannot tell whether this step's message arrived. Check the agent's history: resend only if it has no such submission, otherwise stop the run.", remedy: "continue" }],
    steps: [
      state("coordinator", "done", "No specialist needed."),
      state("author", "needs_attention", null, { pendingMessage: "[Workflow \"Payment incident team\" · Step \"Author\"] …" }),
      state("verify", "pending", null), state("review", "pending", null), state("accept", "pending", null),
    ],
    team: runTeam("implementation", [], { unknownDelivery: ["author"] }),
  };
  // Mid-revision: the review sent the work back once and the author is on its second round.
  const revision: WorkflowRun = {
    ...base("team-revision", now - 120_000, "implementation", ["ledger", "tests"], "Stop duplicate captures when the gateway times out"),
    status: "running",
    sendBacks: { "review>author": 1 },
    steps: [
      state("coordinator", "done", "The ledger and the tests specialists help here."),
      state("ledger", "done", "Retries call capture() without the order's idempotency key (payments/capture.rs:88)."),
      state("tests", "done", "tests/capture_retry.rs reproduces the duplicate capture in three lines."),
      state("author", "running", "Pass the idempotency key on retry.", { rounds: 2, sentBack: 1, threadId: "codex:author-mock" }),
      state("verify", "pending", "cargo test -p payments: 84 passed.", { rounds: 1 }),
      state("review", "awaiting_fix", "The retry path is fixed, but the refund path still captures twice.\n```arco-review\n{\"pass\": false, \"comments\": [{\"step\": \"author\", \"text\": \"Refunds after a timeout still capture twice; reuse the key there too.\"}, {\"step\": \"author\", \"text\": \"Add a test for the refund path.\"}]}\n```", { rounds: 1, sendBackUsed: 1 }),
      state("accept", "pending", null, { rounds: 0 }),
    ],
    team: runTeam("implementation", ["ledger", "tests"], {
      sendBackNotes: [reviewNote(["Refunds after a timeout still capture twice; reuse the key there too.", "Add a test for the refund path."])],
    }),
  };
  // Two specialists side by side: one works, one waits for the user's answer in its session.
  const parallel: WorkflowRun = {
    ...base("team-parallel", now - 60_000, "analysis", ["ledger", "tests"], "Which code paths can capture a payment twice?"),
    status: "needs_attention",
    steps: [
      state("coordinator", "done", "The ledger and the tests specialists help here."),
      state("ledger", "running", null, { threadId: "codex:ledger-mock" }),
      state("tests", "awaiting_input", null, { threadId: "claude:tests-mock" }),
      state("synthesis", "pending", null),
    ],
    team: runTeam("analysis", ["ledger", "tests"]),
  };
  // Stopped, but the author's session did not stop when asked: its own stop ends it.
  const stopped: WorkflowRun = {
    ...base("team-stopped", now - 30_000, "implementation", [], "Rename the retry setting to captureRetryLimit"),
    status: "stopped",
    attention: [{ stepId: "author", reason: "This step's session may still be running. Open it to stop it", remedy: "continue" }],
    steps: [
      state("coordinator", "done", "No specialist needed."),
      state("author", "stopped", null, { threadId: "codex:author-stuck" }),
      state("verify", "pending", null), state("review", "pending", null), state("accept", "pending", null),
    ],
    team: runTeam("implementation", []),
  };
  return [analysis, accept, planning, unknown, revision, parallel, stopped];
}

type Handlers = {
  [M in
    | "workflows.previewTeam"
    | "workflows.templates"
    | "workflows.saveTemplate"
    | "workflows.deleteTemplate"
    | "workflows.start"
    | "workflows.list"
    | "workflows.get"
    | "workflows.decide"
    | "workflows.setLimit"
    | "workflows.resume"
    | "workflows.stopStep"
    | "workflows.stop"
    | "workflows.archive"]: (params: Params<M>) => Result<M>;
};

/** A small timed simulation of the core's workflow engine, for the browser mock. */
export class MockWorkflows {
  private templates: WorkflowTemplate[] = [team, demo, custom];
  private runs = new Map<string, WorkflowRun>(seededRuns(Date.now()).map((run) => [run.id, run]));

  constructor(private host: MockHost) {}

  private preview(params: Params<"workflows.previewTeam">): WorkflowTeamPreview {
    const template = this.templates.find((t) => t.id === params.templateId);
    if (!template?.team) throw new RpcFailure("not_found", "Unknown workflow template");
    if (template.updatedAt !== params.templateUpdatedAt) throw new RpcFailure("bad_request", "Workflow changed. Review the team before starting.");
    const models = params.models ?? {};
    const route = params.policy?.route;
    if (params.mode === "custom" && !template.team.custom) throw new RpcFailure("bad_request", "No custom graph");
    const roster: WorkflowTeamMember[] = params.mode === "custom" ? template.steps.map(s => ({
      role: "custom", roleId: s.id, title: s.title, agentId: s.agentId, account: null,
      options: { ...s.options, ...(Object.hasOwn(models, s.id) && { model: models[s.id] }) },
      access: s.agentId ? "unknown" : "read", planNote: false, needsConfirmation: !!s.agentId, conditional: false,
    })) : members(template.team, params.mode, models).filter((m) =>
      route === "direct" ? !["coordinator","specialist"].includes(m.role) :
        route === "consult" || route === "parallel_review" ? m.role !== "coordinator" : true);
    if (route === "consult" || route === "parallel_review") for (const m of roster) m.conditional = false;
    return {
      templateId: template.id, templateUpdatedAt: template.updatedAt, cwd: params.cwd, mode: params.mode, models, members: roster,
      policy: params.policy,
      sendBackLimit: params.policy?.maxRevisions ?? template.team.reviewer.sendBackLimit, acceptanceLimit: template.team.acceptance.sendBackLimit,
      token: JSON.stringify([template.id, template.updatedAt, params.cwd, params.mode, models, params.policy]),
    };
  }

  handlers(): Handlers {
    return {
      "workflows.previewTeam": (params) => this.preview(params),
      "workflows.templates": () => ({ templates: this.templates }),
      "workflows.saveTemplate": ({ template }) => {
        if (template.steps.some((step) => !Number.isInteger(step.sendBackLimit) || step.sendBackLimit < 0 || step.sendBackLimit > MAX_SEND_BACK_LIMIT)) {
          throw new RpcFailure("bad_request", "Invalid send-back limit");
        }
        const previous = this.templates.find((t) => t.id === template.id);
        if (template.updatedAt !== (previous?.updatedAt ?? 0)) {
          throw new RpcFailure("bad_request", "Workflow changed or was deleted. Reopen the template before saving.");
        }
        const saved = { ...template, updatedAt: Math.max(Date.now(), template.updatedAt + 1) };
        this.templates = [saved, ...this.templates.filter((t) => t.id !== template.id)];
        return { template: saved };
      },
      "workflows.deleteTemplate": ({ templateId }) => {
        this.templates = this.templates.filter((t) => t.id !== templateId);
        return {};
      },
      "workflows.start": (params) => ({ run: this.start(params) }),
      "workflows.list": ({ beforeId, limit, includeArchived }) => {
        const runs = [...this.runs.values()].filter((r) => (includeArchived || !r.archived) && (!beforeId || r.id < beforeId))
          .sort((a, b) => b.id.localeCompare(a.id));
        const page = runs.slice(0, limit);
        return { runs: structuredClone(page), nextBefore: runs.length > page.length ? page.at(-1)?.id : undefined };
      },
      "workflows.get": ({ runId }) => ({ run: this.run(runId) }),
      "workflows.decide": ({ runId, stepId, decision, note, runVersion }) =>
        this.change(runId, (run) => {
          const state = this.state(run, stepId);
          if (decision === "accept_report" && (!run.team || stepId !== TEAM.acceptance || state.status !== "awaiting_decision")) throw new RpcFailure("bad_request", "No report to accept");
          // As the host does: a team decision names the run it was made on, a send-back gives a
          // reason and stays within its limit, while approval stays possible.
          if (run.team) {
            if (runVersion !== run.updatedAt) throw new RpcFailure("bad_request", "The run changed since this was shown. Review it again.");
            if (stepId === TEAM.coordinator && run.team.assignments.length && !run.team.selection) {
              if (decision !== "dispatch") throw new RpcFailure("bad_request", "Confirm the assignments first");
              const saved = run.template.team!;
              const specialists = run.team.assignments.map((a, i) => {
                const step = saved.specialists.find((s) => s.id === a.role)!;
                const id = "task-" + (i + 1);
                const title = step.title + " · " + (i + 1);
                run.team!.members.push({ ...run.team!.members.find((m) => m.roleId === a.role)!, roleId: id, title });
                if (run.stepTasks && Object.hasOwn(run.stepTasks, a.role)) run.stepTasks[id] = run.stepTasks[a.role]!;
                return { ...step, title, id, prompt: step.prompt + "\n" + a.task };
              });
              saved.specialists.push(...specialists);
              run.team.selection = specialists.map((s) => s.id);
              run.template.steps = expand(saved, run.team.mode, run.team.selection, run.team);
              run.steps.push(...run.template.steps.slice(1).map((s) => ({stepId:s.id,status:"pending" as const,threadId:null,cwd:null,rounds:0,sentBack:0,sendBackUsed:0,feedback:[],result:null})));
              if (run.team.mode === "analysis") run.team.resultStep = TEAM.synthesis;
              state.status = "done";
              run.attention = [];
              return;
            }
            if (decision === "dispatch") throw new RpcFailure("bad_request", "No dispatch to approve");
            if (typeof decision === "object" && "add_task" in decision) {
              const {role, task} = decision.add_task;
              const source = run.template.team!.specialists.find(s => s.id === role);
              if (!source || !task.trim() || !run.team.selection || state.status !== "pending") throw new RpcFailure("bad_request", "No active assignment");
              const id = "extra-" + (run.team.selection.length + 1);
              const title = source.title + " · " + (run.team.selection.length + 1);
              const at = run.steps.indexOf(state);
              run.team.selection.push(id);
              run.team.members.push({...run.team.members.find(m => m.roleId === role)!,roleId:id,title});
              const extra = {...source, id, title, prompt:source.prompt + "\n" + task, next:[stepId]};
              run.template.team!.specialists.push(extra);
              run.template.steps.splice(at, 0, extra);
              run.steps.splice(at,0,{stepId:id,status:"pending",threadId:null,cwd:null,rounds:0,sentBack:0,sendBackUsed:0,feedback:[],result:null});
              this.def(run,TEAM.coordinator).next.push(id);
              return;
            }
            if (decision === "approve" && stepId === TEAM.acceptance) throw new RpcFailure("bad_request", "Accept the report explicitly");
            if (decision !== "approve" && decision !== "accept_report") {
              if (!note?.trim()) throw new RpcFailure("bad_request", "Say what should change before sending the work back");
              if (state.sendBackUsed >= this.def(run, stepId).sendBackLimit) throw new RpcFailure("bad_request", "No send-backs are left. Approve the work or stop the run.");
            }
          }
          run.attention = run.attention.filter((a) => a.stepId !== stepId);
          if (decision === "approve" || decision === "accept_report") state.status = "done";
          else {
            const back = this.def(run, stepId).sendBack;
            if (!back.length) return this.attention(run, stepId, "Sent back, but this step has no step to send back to", "decide");
            const target = typeof decision === "object" && "send_back_to" in decision ? decision.send_back_to.target : undefined;
            if (target !== undefined && !back.includes(target)) throw new RpcFailure("bad_request", "Invalid target");
            this.sendBack(run, stepId, note?.trim() || "Not approved yet", target, true);
          }
        }),
      "workflows.setLimit": ({ runId, stepId, limit, runVersion }) =>
        this.change(runId, (run) => {
          if (run.team && runVersion !== run.updatedAt) throw new RpcFailure("bad_request", "Stale run");
          this.setLimit(run, stepId, limit);
        }),
      "workflows.resume": ({ runId, stepId, notDelivered, runVersion }) =>
        this.change(runId, (run) => {
          if (run.status === "done" || run.status === "stopped") throw new RpcFailure("bad_request", "This workflow has ended");
          if (run.team && (runVersion !== run.updatedAt || !!notDelivered !== run.team.unknownDelivery.includes(stepId))) throw new RpcFailure("bad_request", "The run changed since this was shown. Review it again.");
          if (run.team?.unknownDelivery.includes(stepId)) {
            if (!notDelivered) throw new RpcFailure("bad_request", "Check the agent's history first, or stop the run.");
            run.team.unknownDelivery = run.team.unknownDelivery.filter((id) => id !== stepId);
          }
          if (run.attention.some((a) => a.stepId === stepId && a.remedy === "raise_limit")) {
            if (run.team) throw new RpcFailure("bad_request", "Raise the limit explicitly");
            return this.setLimit(run, stepId, this.state(run, stepId).sendBackUsed + 1);
          }
          run.attention = run.attention.filter((a) => a.stepId !== stepId);
          this.state(run, stepId).status = "running";
        }),
      "workflows.stopStep": ({ runId, stepId, runVersion }) => this.change(runId, (run) => {
        if (run.team && runVersion !== run.updatedAt) throw new RpcFailure("bad_request", "Stale run");
        this.attention(run, stepId, "You stopped this step", "continue");
      }),
      "workflows.stop": ({ runId }) =>
        this.change(runId, (run) => {
          // A late stop leaves a finished run finished.
          if (run.status === "done") return;
          for (const s of run.steps) if (s.status !== "done" && s.status !== "pending") s.status = "stopped";
          run.attention = [];
          run.status = "stopped";
        }),
      "workflows.archive": ({ runId, archived }) => this.change(runId, (run) => void (run.archived = archived)),
    };
  }

  private start(params: Params<"workflows.start">): WorkflowRun {
    const template = this.templates.find((t) => t.id === params.templateId);
    if (!template) throw new RpcFailure("not_found", "Unknown workflow template");
    if (template.updatedAt !== params.templateUpdatedAt) throw new RpcFailure("bad_request", "Workflow changed");
    const task = params.task;
    const start = task && typeof task === "object" && "team" in task ? task.team : null;
    if (template.team && !start) throw new RpcFailure("bad_request", "Start a team with its preview and one task for the team");
    let graph = structuredClone(template);
    let runTeam: WorkflowRun["team"];
    if (template.team && start) {
      if (start.policy?.check || start.policy?.writers) throw new RpcFailure("bad_request", "Host commands and worktrees require a real host");
      const preview = this.preview({ templateId: template.id, templateUpdatedAt: template.updatedAt, cwd: params.cwd, mode: start.mode, models: start.models, policy: start.policy });
      if (preview.token !== start.preview) throw new RpcFailure("bad_request", "The team's effective settings changed. Review them again before starting.");
      const needed = preview.members.filter((m) => m.needsConfirmation).map((m) => m.roleId).sort();
      if (JSON.stringify(needed) !== JSON.stringify([...start.acknowledged].sort())) throw new RpcFailure("bad_request", "Confirm the access of every role that may do more than read before starting");
      if (!start.task.trim()) throw new RpcFailure("bad_request", "Describe the task for the team");
      if (start.mode !== "custom") graph = { ...graph, start: [], steps: [{ ...template.team.coordinator, next: [] }] };
      runTeam = { mode: start.mode, members: preview.members, preview: preview.token, settings: {}, unknownDelivery: [], queued: [], truncated: [], drift: [], sendBackNotes: [],
        policy:start.policy, assignments:[], reviewRecords:[], passedReviews:0 };
      graph.team!.reviewer.sendBackLimit = preview.sendBackLimit;
      if (start.mode === "custom") {
        runTeam.selection = [];
        graph.steps.forEach((s, i) => { s.options = preview.members[i]!.options; });
      } else if (start.policy && !["adaptive","delegate"].includes(start.policy.route)) {
        const direct = start.policy.route === "direct";
        runTeam.selection = direct ? [] : graph.team!.specialists.map((s) => s.id);
        graph.steps = expand(graph.team!, start.mode, runTeam.selection, runTeam).slice(1);
        if (!direct) runTeam.resultStep = TEAM.synthesis;
      }
    }
    const now = Date.now();
    const scoped = task && typeof task === "object" && "steps" in task ? task : null;
    const run: WorkflowRun = {
      id: `${now}-${Math.random().toString(16).slice(2, 10)}`,
      template: graph,
      cwd: params.cwd,
      task: start ? start.task : scoped ? scoped.shared : typeof task === "string" ? task : null,
      // A team's notes go to their roles only, like per-step instructions.
      stepTasks: start ? start.supplements : scoped?.steps,
      status: "running",
      team: runTeam,
      steps: graph.steps.map((s) => ({ stepId: s.id, status: "pending", threadId: null, cwd: null, rounds: 0, sentBack: 0, sendBackUsed: 0, feedback: [], result: null })),
      sendBacks: {},
      attention: [],
      archived: false,
      createdAt: now,
      updatedAt: now,
    };
    this.runs.set(run.id, run);
    const timer = setInterval(() => {
      if (run.status === "stopped" || run.status === "done") clearInterval(timer);
      else this.change(run.id, (r) => this.tick(r));
    }, TICK_MS);
    this.tick(run);
    return structuredClone(run);
  }

  /** One step of the simulation: finish running steps, then start the steps whose inputs are done. */
  private tick(run: WorkflowRun) {
    for (const state of run.steps) {
      if (state.status !== "running") continue;
      const def = this.def(run, state.stepId);
      if (run.team?.policy?.route === "delegate" && def.id === TEAM.coordinator && !run.team.selection) {
        run.team.assignments = run.template.team!.specialists.slice(0, 2).map((s) => ({ role:s.id, task:s.prompt }));
        this.attention(run, def.id, "Review the proposed tasks", "decide");
        continue;
      }
      if (run.team?.policy && def.kind === "agent" && def.sendBack.length) {
        const { review } = run.team.policy;
        const count = typeof review === "string" ? 1 : "fixed" in review ? review.fixed : review.dimensions.length;
        run.team.reviewRecords.push({turn: run.team.reviewRecords.length + 1, passIndex: ++run.team.passedReviews, verdict:"pass", summary:"Review complete"});
        if (typeof review === "object" && "fixed" in review && run.team.passedReviews < count) { state.status = "pending"; continue; }
      }
      // A review fails its first round and sends both of its targets back.
      if (!run.team?.policy && def.sendBack.length && state.sendBackUsed === 0) {
        this.sendBack(run, def.id);
        continue;
      }
      state.status = "done";
      state.result = `${def.title} finished.`;
      state.feedback = [];
      // The coordinator's plan expands the graph once: two specialists to analyse, one to implement.
      if (run.team && run.template.team && def.id === TEAM.coordinator && !run.team.selection) {
        const chosen = run.template.team.specialists.slice(0, run.team.mode === "analysis" ? 2 : 1).map((s) => s.id);
        run.team.selection = chosen;
        const steps = expand(run.template.team, run.team.mode, chosen, run.team);
        run.template.steps = steps;
        for (const s of steps.slice(1)) {
          run.steps.push({ stepId: s.id, status: "pending", threadId: null, cwd: null, rounds: 0, sentBack: 0, sendBackUsed: 0, feedback: [], result: null });
        }
        if (run.team.mode === "analysis") run.team.resultStep = chosen.length ? TEAM.synthesis : TEAM.coordinator;
      }
    }
    for (const state of run.steps) {
      if (state.status !== "pending" && state.status !== "awaiting_fix") continue;
      const before = run.template.steps.filter((s) => s.next.includes(state.stepId));
      if (!before.every((s) => this.state(run, s.id).status === "done")) continue;
      const def = this.def(run, state.stepId);
      if (def.kind === "human") {
        state.status = "awaiting_decision";
        continue;
      }
      state.rounds += 1;
      state.status = "running";
      const prompt = [def.prompt, run.task, run.stepTasks?.[def.id]].filter(Boolean).join("\n\n");
      // A team step runs with what the user confirmed, a model chosen for this launch included.
      const member = run.team?.members.find((m) => m.roleId === def.id);
      const agent = member?.agentId ?? def.agentId ?? "codex";
      state.threadId ??= this.host.startThread(agent, run.cwd, `[Workflow "${run.template.name}" · Step "${def.title}"]\n${prompt}`, member?.options ?? def.options, {
        runId: run.id,
        stepId: def.id,
        title: `${def.title} · ${run.template.name}`,
      });
    }
  }

  private setLimit(run: WorkflowRun, stepId: string, limit: number) {
    const shared = run.team?.members.some(m => m.roleId === stepId && m.role === "reviewer");
    const applies = (id: string) => id === stepId || (shared && run.team!.members.some(m => m.roleId === id && m.role === "reviewer"));
    const used = shared ? reviewUsed(run) : this.state(run, stepId).sendBackUsed;
    if (run.status === "done" || run.status === "stopped" || !Number.isInteger(limit) || limit < used || limit > MAX_SEND_BACK_LIMIT) {
      throw new RpcFailure("bad_request", "Invalid limit for this run");
    }
    for (const step of run.template.steps) if (applies(step.id)) step.sendBackLimit = limit;
    const waiting = run.attention.find(a => applies(a.stepId) && a.remedy === "raise_limit");
    if (limit > used && waiting) {
      run.attention = run.attention.filter(a => a !== waiting);
      this.sendBack(run, waiting.stepId);
    }
  }

  private sendBack(run: WorkflowRun, from: string, note?: string, selected?: string, manual = false) {
    const reviewer = this.state(run, from);
    const def = this.def(run, from);
    const round = reviewer.sendBackUsed + 1;
    const pending = def.sendBack.filter((id) => this.state(run, id).feedback.some((f) => f.fromStep === from && f.round === round));
    const recipients = selected ? [selected] : pending.length ? pending : def.sendBack;
    for (const target of recipients) {
      const state = this.state(run, target);
      if (!state.feedback.some((f) => f.fromStep === from && f.round === round)) {
        state.feedback.push({ fromStep: from, comments: [note ?? `Fix the edge cases in ${this.def(run, target).title}`], round });
      }
    }
    if ((run.team && def.kind === "agent" ? reviewUsed(run) + 1 : round) > def.sendBackLimit) {
      return this.attention(run, from, `Sent back ${reviewer.sendBackUsed}/${def.sendBackLimit} times and still not passed`, "raise_limit");
    }
    reviewer.sendBackUsed = round;
    if (run.team) run.team.passedReviews = 0;
    reviewer.status = "awaiting_fix";
    for (const target of recipients) {
      const state = this.state(run, target);
      state.sentBack += 1;
      state.status = "pending";
      run.sendBacks[`${from}>${target}`] = (run.sendBacks[`${from}>${target}`] ?? 0) + 1;
      run.team?.sendBackNotes.push({
        fromStep: from, toStep: target, round, manual: manual || def.kind === "human",
        comments: state.feedback.filter((f) => f.fromStep === from && f.round === round).flatMap((f) => f.comments),
      });
    }
    // As the host does: what lies between the targets and the step that sent them back runs again
    // before it, so a review never sees the earlier verification.
    const upstream = this.ancestors(run, from);
    const queue = [...recipients];
    const seen = new Set(queue);
    while (queue.length) {
      for (const next of this.def(run, queue.shift()!).next) {
        if (!upstream.has(next) || seen.has(next)) continue;
        seen.add(next);
        const state = this.state(run, next);
        if (state.status === "done") state.status = "pending";
        queue.push(next);
      }
    }
  }

  private ancestors(run: WorkflowRun, id: string) {
    const found = new Set<string>();
    const queue = [id];
    while (queue.length) {
      const current = queue.shift()!;
      for (const s of run.template.steps) {
        if (s.next.includes(current) && !found.has(s.id)) {
          found.add(s.id);
          queue.push(s.id);
        }
      }
    }
    return found;
  }

  private attention(run: WorkflowRun, stepId: string, reason: string, remedy: "raise_limit" | "decide" | "continue") {
    this.state(run, stepId).status = "needs_attention";
    run.attention = [...run.attention.filter((a) => a.stepId !== stepId), { stepId, reason, remedy }];
  }

  private change(runId: string, edit: (run: WorkflowRun) => void) {
    const run = this.run(runId);
    edit(run);
    if (run.status !== "stopped") {
      const waiting = run.attention.length > 0 || run.steps.some((s) => s.status === "awaiting_decision");
      run.status = waiting ? "needs_attention" : run.steps.every((s) => s.status === "done") ? "done" : "running";
    }
    run.updatedAt = Math.max(Date.now(), run.updatedAt + 1);
    this.host.emit({ event: "workflows.updated", data: { run: structuredClone(run) } });
    return { run: structuredClone(run) };
  }

  private run(id: string) {
    const run = this.runs.get(id);
    if (!run) throw new RpcFailure("not_found", "Unknown workflow run");
    return run;
  }

  private state(run: WorkflowRun, id: string) {
    return run.steps.find((s) => s.stepId === id)!;
  }

  private def(run: WorkflowRun, id: string) {
    return run.template.steps.find((s) => s.id === id)!;
  }
}
