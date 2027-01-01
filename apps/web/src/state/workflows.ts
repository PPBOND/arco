import { create } from "zustand";
import { client } from "~/api/client";
import type { WorkflowDecision } from "~/api/bindings/WorkflowDecision";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowRunStatus } from "~/api/bindings/WorkflowRunStatus";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { WorkflowTeamPreview } from "~/api/bindings/WorkflowTeamPreview";
import type { WorkflowTeamPreviewParams } from "~/api/bindings/WorkflowTeamPreviewParams";
import type { WorkflowTeamStart } from "~/api/bindings/WorkflowTeamStart";
import { RpcFailure } from "~/api/protocol";
import { useStore } from "./store";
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

/**
 * The socket holds requests while it reconnects and sends them later. A decision or a start must
 * never go out after the user has left the view that showed it, so writes need a live connection.
 */
export const isOnline = () => useStore.getState().connection === "open";

async function withRun(request: () => Promise<{ run: WorkflowRun }>) {
  if (!isOnline()) return null;
  try {
    const { run } = await request();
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
      if (!more) {
        // An older run that was live when the list was last read may have moved on meanwhile,
        // as during a disconnect. The first page alone would leave it as it was.
        const listed = new Set(page.runs.map((r) => r.id));
        const stale = Object.values(runs).filter((r) => !listed.has(r.id) && (r.status === "running" || r.status === "needs_attention"));
        for (const run of stale.slice(0, 20)) void workflowActions.get(run.id);
      }
    } catch (error) {
      set({ loaded: true });
      toast.error(errorMessage(error));
    } finally {
      set({ loading: false });
    }
  },

  async get(runId: string) {
    try {
      const { run } = await client().request("workflows.get", { runId });
      upsertRun(run);
      return run;
    } catch (error) {
      toast.error(errorMessage(error));
      return null;
    }
  },

  async saveTemplate(template: WorkflowTemplate) {
    try {
      const team=template.team;
      const enhanced = team && (team.consensus!=null || team.specialistLinks || team.specialistTypes || team.specialistAliases || team.specialistModes || team.requiredSpecialists);
      const saved = await client().request(enhanced ? "workflows.saveTeamV2" : "workflows.saveTemplate", { template });
      upsertTemplate(saved.template);
      if (saved.template.team?.specialistLinks) {
        // Other teams can acquire a new revision in the same save.
        try {
          const refreshed = await client().request("workflows.templates", {});
          for (const item of refreshed.templates) {
            const old = get().templates.find(t => t.id === item.id);
            if (old && old.updatedAt < item.updatedAt) upsertTemplate(item);
          }
        } catch (error) { toast.error(errorMessage(error)); }
      }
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
    return withRun(() => client().request("workflows.start", { templateId: template.id, templateUpdatedAt: template.updatedAt, cwd, task: task || undefined, isolateParallel }));
  },
  /** Fails closed: an older host without the method needs an upgrade, never an ordinary start. */
  async previewTeam(params: WorkflowTeamPreviewParams): Promise<{ preview: WorkflowTeamPreview } | { error: string; upgrade: boolean }> {
    try {
      return { preview: await client().request("workflows.previewTeam", params) };
    } catch (error) {
      const upgrade = error instanceof RpcFailure && /^Unknown (workflow method|RPC|method)/.test(error.message);
      return { error: errorMessage(error), upgrade };
    }
  },
  async loadOrigin(originThreadId: string) {
    if (!isOnline()) return;
    try {
      const page = await client().request("workflows.list", { originThreadId, includeArchived:true, limit: 20 });
      for (const run of page.runs) if (run.team?.originThreadId === originThreadId) upsertRun(run);
    } catch (error) { toast.error(errorMessage(error)); }
  },
  sendResult(runId: string) {
    return withRun(() => client().request("workflows.sendResult", { runId }));
  },
  // Full reports are scoped to the visible delivery. Never cache them on every chat card.
  async delivery(runId: string, runVersion: number) {
    if (!isOnline()) return null;
    try {
      return await client().request("workflows.delivery", { runId, runVersion });
    } catch {
      // The delivery panel keeps its existing previews and owns the retry control.
      return null;
    }
  },
  async startSpecialist(template: WorkflowTemplate, cwd: string, team: WorkflowTeamStart) {
    if (!isOnline()) return null;
    try {
      return await client().request("workflows.startSpecialist", { templateId: template.id, templateUpdatedAt: template.updatedAt, cwd, task: { team } });
    } catch (error) { toast.error(errorMessage(error)); return null; }
  },
  startTeam(template: WorkflowTemplate, cwd: string, team: WorkflowTeamStart) {
    return withRun(() => client().request("workflows.start", { templateId: template.id, templateUpdatedAt: template.updatedAt, cwd, task: { team } }));
  },
  /**
   * `notDelivered` confirms that the user checked the agent's history and found no submission.
   * It names the run as the user saw it, so a late confirmation cannot authorize a later message.
   */
  resumeNotDelivered(run: WorkflowRun, stepId: string) {
    return withRun(() => client().request("workflows.resume", { runId: run.id, stepId, notDelivered: true, runVersion: run.updatedAt }));
  },
  /** A team decision names the run it was made on, so that it cannot settle a later round. */
  decide(run: WorkflowRun, stepId: string, decision: WorkflowDecision, note?: string) {
    const runVersion = run.team ? run.updatedAt : undefined;
    return withRun(() => client().request("workflows.decide", { runId: run.id, stepId, decision, note, runVersion }));
  },
  setLimit(run: WorkflowRun, stepId: string, limit: number) {
    return withRun(() => client().request("workflows.setLimit", { runId: run.id, stepId, limit, runVersion: run.team ? run.updatedAt : undefined }));
  },
  resume(run: WorkflowRun, stepId: string) {
    return withRun(() => client().request("workflows.resume", { runId: run.id, stepId, runVersion: run.team ? run.updatedAt : undefined }));
  },
  stopStep(run: WorkflowRun, stepId: string) {
    return withRun(() => client().request("workflows.stopStep", { runId: run.id, stepId, runVersion: run.team ? run.updatedAt : undefined }));
  },
  stop(runId: string) {
    return withRun(() => client().request("workflows.stop", { runId }));
  },
  archive(runId: string, archived: boolean) {
    return withRun(() => client().request("workflows.archive", { runId, archived }));
  },
};

/** Sidebar order: what needs the user first, then what runs, then the rest by recency. */
export function runGroup(status: WorkflowRunStatus): "attention" | "running" | "recent" {
  if (status === "needs_attention") return "attention";
  if (status === "running") return "running";
  return "recent";
}
