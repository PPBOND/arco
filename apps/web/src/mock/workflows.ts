import type { ServerEvent } from "~/api/bindings/ServerEvent";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { MAX_SEND_BACK_LIMIT, type Params, type Result, RpcFailure } from "~/api/protocol";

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

type Handlers = {
  [M in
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
  private templates: WorkflowTemplate[] = [demo];
  private runs = new Map<string, WorkflowRun>();

  constructor(private host: MockHost) {}

  handlers(): Handlers {
    return {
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
      "workflows.decide": ({ runId, stepId, decision, note }) =>
        this.change(runId, (run) => {
          const state = this.state(run, stepId);
          run.attention = run.attention.filter((a) => a.stepId !== stepId);
          if (decision === "approve") state.status = "done";
          else {
            const back = this.def(run, stepId).sendBack;
            if (!back.length) return this.attention(run, stepId, "Sent back, but this step has no step to send back to", "decide");
            const target = typeof decision === "object" ? decision.send_back_to.target : undefined;
            if (target !== undefined && !back.includes(target)) throw new RpcFailure("bad_request", "Invalid target");
            this.sendBack(run, stepId, note || "Not approved yet", target);
          }
        }),
      "workflows.setLimit": ({ runId, stepId, limit }) =>
        this.change(runId, (run) => this.setLimit(run, stepId, limit)),
      "workflows.resume": ({ runId, stepId }) =>
        this.change(runId, (run) => {
          if (run.attention.some((a) => a.stepId === stepId && a.remedy === "raise_limit")) {
            return this.setLimit(run, stepId, this.state(run, stepId).sendBackUsed + 1);
          }
          run.attention = run.attention.filter((a) => a.stepId !== stepId);
          this.state(run, stepId).status = "running";
        }),
      "workflows.stopStep": ({ runId, stepId }) => this.change(runId, (run) => this.attention(run, stepId, "You stopped this step", "continue")),
      "workflows.stop": ({ runId }) =>
        this.change(runId, (run) => {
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
    const now = Date.now();
    const run: WorkflowRun = {
      id: `${now}-${Math.random().toString(16).slice(2, 10)}`,
      template: structuredClone(template),
      cwd: params.cwd,
      task: typeof params.task === "object" ? params.task.shared : params.task ?? null,
      stepTasks: typeof params.task === "object" ? params.task.steps : undefined,
      status: "running",
      steps: template.steps.map((s) => ({ stepId: s.id, status: "pending", threadId: null, cwd: null, rounds: 0, sentBack: 0, sendBackUsed: 0, feedback: [], result: null })),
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
      // A review fails its first round and sends both of its targets back.
      if (def.sendBack.length && state.sendBackUsed === 0) {
        this.sendBack(run, def.id);
        continue;
      }
      state.status = "done";
      state.result = `${def.title} finished.`;
      state.feedback = [];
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
      state.threadId ??= this.host.startThread(def.agentId ?? "codex", run.cwd, `[Workflow "${run.template.name}" · Step "${def.title}"]\n${prompt}`, def.options, {
        runId: run.id,
        stepId: def.id,
        title: `${def.title} · ${run.template.name}`,
      });
    }
  }

  private setLimit(run: WorkflowRun, stepId: string, limit: number) {
    const used = this.state(run, stepId).sendBackUsed;
    if (run.status === "done" || run.status === "stopped" || !Number.isInteger(limit) || limit < used || limit > MAX_SEND_BACK_LIMIT) {
      throw new RpcFailure("bad_request", "Invalid limit for this run");
    }
    this.def(run, stepId).sendBackLimit = limit;
    if (limit > used && run.attention.some((a) => a.stepId === stepId && a.remedy === "raise_limit")) {
      run.attention = run.attention.filter((a) => a.stepId !== stepId);
      this.sendBack(run, stepId);
    }
  }

  private sendBack(run: WorkflowRun, from: string, note?: string, selected?: string) {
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
    if (round > def.sendBackLimit) {
      return this.attention(run, from, `Sent back ${reviewer.sendBackUsed}/${def.sendBackLimit} times and still not passed`, "raise_limit");
    }
    reviewer.sendBackUsed = round;
    reviewer.status = "awaiting_fix";
    for (const target of recipients) {
      const state = this.state(run, target);
      state.sentBack += 1;
      state.status = "pending";
      run.sendBacks[`${from}>${target}`] = (run.sendBacks[`${from}>${target}`] ?? 0) + 1;
    }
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
