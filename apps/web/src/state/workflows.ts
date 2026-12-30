import { create } from "zustand";
import { client } from "~/api/client";
import type { WorkflowDecision } from "~/api/bindings/WorkflowDecision";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowRunStatus } from "~/api/bindings/WorkflowRunStatus";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { errorMessage, toast } from "./toast";

interface WorkflowState {
  templates: WorkflowTemplate[];
  /** Runs by id, archived ones included once loaded. */
  runs: Record<string, WorkflowRun>;
  loaded: boolean;
  loading?: boolean;
  before?: string;
  /** A pending send outlives a popup that closes before its receipt arrives. */
  sending: ReadonlySet<string>;
}

export const useWorkflows = create<WorkflowState>(() => ({ templates: [], runs: {}, loaded: false, sending: new Set() }));

const { setState: set, getState: get } = useWorkflows;

/** From `workflows.updated` and every action's result: the core sends whole runs. */
export function upsertRun(run: WorkflowRun) {
  const current = get().runs[run.id];
  if (current && current.updatedAt >= run.updatedAt) return;
  set({ runs: { ...get().runs, [run.id]: run } });
}

function upsertTemplate(template: WorkflowTemplate) {
  const templates = get().templates.filter((t) => t.id !== template.id);
  set({ templates: [template, ...templates] });
}

async function withRun(request: Promise<{ run: WorkflowRun }>) {
  try {
    const { run } = await request;
    upsertRun(run);
    return run;
  } catch (error) {
    toast.error(errorMessage(error));
    return null;
  }
}

export const workflowActions = {
  async whileSending(threadId: string, send: () => Promise<void>) {
    if (get().sending.has(threadId)) return;
    set({ sending: new Set(get().sending).add(threadId) });
    try {
      await send();
    } finally {
      const sending = new Set(get().sending);
      sending.delete(threadId);
      set({ sending });
    }
  },
  async load(more = false) {
    if (get().loading) return;
    set({ loading: true });
    try {
      const [templates, page] = await Promise.all([
        more ? null : client().request("workflows.templates", {}),
        client().request("workflows.list", { includeArchived: true, beforeId: more ? get().before : undefined, limit: 20 }),
      ]);
      const runs = { ...get().runs };
      for (const run of page.runs) {
        if ((runs[run.id]?.updatedAt ?? -1) < run.updatedAt) runs[run.id] = run;
      }
      set({ templates: templates?.templates ?? get().templates, runs, before: page.nextBefore, loaded: true });
    } catch (error) {
      set({ loaded: true });
      toast.error(errorMessage(error));
    } finally {
      set({ loading: false });
    }
  },

  get(runId: string) {
    return withRun(client().request("workflows.get", { runId }));
  },

  async saveTemplate(template: WorkflowTemplate) {
    try {
      const saved = await client().request("workflows.saveTemplate", { template });
      upsertTemplate(saved.template);
      return saved.template;
    } catch (error) {
      toast.error(errorMessage(error));
      try {
        const { templates } = await client().request("workflows.templates", {});
        const latest = templates.find((t) => t.id === template.id);
        const cached = get().templates.find((t) => t.id === template.id);
        if (latest && (!cached || latest.updatedAt > cached.updatedAt)) upsertTemplate(latest);
        if (!latest && cached && cached.updatedAt === template.updatedAt) {
          set({ templates: get().templates.filter((t) => t.id !== template.id) });
        }
      } catch (refreshError) {
        toast.error(errorMessage(refreshError));
      }
      return null;
    }
  },

  async deleteTemplate(templateId: string) {
    try {
      await client().request("workflows.deleteTemplate", { templateId });
      set({ templates: get().templates.filter((t) => t.id !== templateId) });
    } catch (error) {
      toast.error(errorMessage(error));
    }
  },

  start(template: WorkflowTemplate, cwd: string, task: string | { shared: string | null; steps: Record<string, string> }, isolateParallel: boolean) {
    return withRun(client().request("workflows.start", { templateId: template.id, templateUpdatedAt: template.updatedAt, cwd, task: task || undefined, isolateParallel }));
  },
  decide(runId: string, stepId: string, decision: WorkflowDecision, note?: string) {
    return withRun(client().request("workflows.decide", { runId, stepId, decision, note }));
  },
  setLimit(runId: string, stepId: string, limit: number) {
    return withRun(client().request("workflows.setLimit", { runId, stepId, limit }));
  },
  resume(runId: string, stepId: string) {
    return withRun(client().request("workflows.resume", { runId, stepId }));
  },
  stopStep(runId: string, stepId: string) {
    return withRun(client().request("workflows.stopStep", { runId, stepId }));
  },
  stop(runId: string) {
    return withRun(client().request("workflows.stop", { runId }));
  },
  archive(runId: string, archived: boolean) {
    return withRun(client().request("workflows.archive", { runId, archived }));
  },
};

/** Sidebar order: what needs the user first, then what runs, then the rest by recency. */
export function runGroup(status: WorkflowRunStatus): "attention" | "running" | "recent" {
  if (status === "needs_attention") return "attention";
  if (status === "running") return "running";
  return "recent";
}
