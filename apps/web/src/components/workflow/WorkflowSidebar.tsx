import { useMemo, useState } from "react";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import { AgentIcon } from "~/components/AgentIcon";
import { ChevronDownIcon, ChevronRightIcon, HandIcon, PlusIcon, TreeStructureIcon } from "~/components/icons";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { runGroup, useWorkflows } from "~/state/workflows";
import { NEW_FLOW_ROUTE } from "./team";

const RECENT = 5;

const row =
  "flex h-7 w-full min-w-0 items-center gap-2 rounded-(--control-radius) px-(--sidebar-row-content-inset) text-start text-sm text-sidebar-foreground hover:bg-sidebar-row-hover";

/** Mount step rows only on demand, including the history of completed runs. */
export function WorkflowSidebarSection() {
  const t = useT();
  const runs = useWorkflows((s) => s.runs);
  const editing = useStore((s) => s.route.view === "workflow" && s.route.templateId !== null);
  const active = useStore((s) => s.route.view === "workflow");
  const openRun = useStore((s) => (s.route.view === "workflow" ? s.route.runId : null));
  const [showRecent, setShowRecent] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);
  const runRow = (run: WorkflowRun) => (
    <RunRow key={run.id} run={run} open={openRun === run.id} expanded={expanded === run.id}
      toggle={() => setExpanded(expanded === run.id ? null : run.id)} />
  );
  const groups = useMemo(() => {
    const result = { attention: [] as WorkflowRun[], running: [] as WorkflowRun[], recent: [] as WorkflowRun[] };
    for (const run of Object.values(runs)) if (!run.archived) result[runGroup(run.status)].push(run);
    for (const group of Object.values(result)) group.sort((a, b) => b.updatedAt - a.updatedAt);
    return result;
  }, [runs]);

  return (
    <div className="flex max-h-[34%] shrink-0 flex-col gap-0.5 overflow-y-auto overscroll-contain px-2 pb-2 [&>*]:shrink-0">
      <div className="flex items-center gap-1 text-sm font-medium text-sidebar-foreground">
        <button type="button" aria-current={active ? "page" : undefined}
          className={cn(row, "h-8 cursor-pointer gap-2.5", active && "bg-primary/10 text-primary")}
          onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: null })}>
          <TreeStructureIcon className="size-4" />
          {t("workflow.sidebar")}
        </button>
        {!editing && (
          <button type="button" aria-label={t("workflow.newTemplate")} title={t("workflow.newTemplate")} className="grid size-7 cursor-pointer place-items-center rounded-lg text-sidebar-muted-foreground hover:bg-sidebar-row-hover hover:text-sidebar-foreground"
            onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: NEW_FLOW_ROUTE })}>
            <PlusIcon className="size-4" />
          </button>
        )}
      </div>
      {groups.attention.length ? <GroupTitle text={t("workflow.groupAttention")} /> : null}
      {groups.attention.map(runRow)}
      {groups.running.length ? <GroupTitle text={t("workflow.groupRunning")} /> : null}
      {groups.running.map(runRow)}
      {groups.recent.length ? (
        <button type="button" className={cn(row, "h-6 text-xs text-sidebar-muted-foreground")} onClick={() => setShowRecent(!showRecent)}>
          {showRecent ? <ChevronDownIcon className="size-3" /> : <ChevronRightIcon className="size-3" />}
          {t("workflow.groupRecent", { n: groups.recent.length })}
        </button>
      ) : null}
      {showRecent ? groups.recent.slice(0, RECENT).map(runRow) : null}
    </div>
  );
}

function GroupTitle({ text }: { text: string }) {
  return <div className="px-(--sidebar-row-content-inset) pt-1 text-[11px] text-sidebar-muted-foreground">{text}</div>;
}

function RunRow({ run, open, expanded, toggle }: { run: WorkflowRun; open: boolean; expanded: boolean; toggle: () => void }) {
  const t = useT();
  const done = useMemo(() => run.steps.reduce((n, s) => n + Number(s.status === "done"), 0), [run.steps]);
  const statuses = useMemo(() => expanded ? new Map(run.steps.map((s) => [s.stepId, s.status])) : null, [expanded, run.steps]);
  const tone =
    run.status === "needs_attention" ? "bg-warning animate-pulse" : run.status === "running" ? "bg-info animate-pulse" : run.status === "done" ? "bg-success" : "bg-muted-foreground";
  const go = () => actions.navigate({ view: "workflow", runId: run.id, templateId: null });
  return (
    <>
      <div className="flex items-center">
        <button type="button" aria-expanded={expanded} aria-label={t(expanded ? "sidebar.hideChildren" : "sidebar.showChildren")}
          onClick={toggle} className="grid size-7 shrink-0 cursor-pointer place-items-center rounded-lg text-sidebar-muted-foreground hover:bg-sidebar-row-hover">
          {expanded ? <ChevronDownIcon className="size-3.5" /> : <ChevronRightIcon className="size-3.5" />}
        </button>
      <button type="button" className={cn(row, "min-w-0 flex-1 ps-1", open && "bg-sidebar-row-active")} onClick={go}>
        <span className={cn("size-2 shrink-0 rounded-full", tone)} />
        <span className="min-w-0 flex-1 truncate">{run.template.name}</span>
        <span className="text-[11px] text-sidebar-muted-foreground tabular-nums">{done}/{run.steps.length}</span>
      </button>
      </div>
      {statuses && run.template.steps.map((step) => (
        <button key={step.id} type="button" className={cn(row, "h-6 ps-7 text-xs text-sidebar-muted-foreground")}
          onClick={(event) => {
            if (step.kind === "agent") event.currentTarget.blur();
            actions.navigate({ view: "workflow", runId: run.id, templateId: null, stepId: step.id });
          }}>
          {step.kind === "human" ? <HandIcon className="size-3.5" /> : <AgentIcon agentId={step.agentId ?? ""} className="size-3.5" />}
          <span className="min-w-0 flex-1 truncate">{step.title}</span>
          <span className="max-w-[46%] truncate text-[11px]">{t(`workflow.status.${statuses.get(step.id) ?? "pending"}` as MessageKey)}</span>
        </button>
      ))}
    </>
  );
}
