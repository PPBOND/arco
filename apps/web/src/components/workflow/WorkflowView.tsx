import { useEffect, useMemo, useState } from "react";
import { ArrowRightIcon, BotIcon, CircleCheckIcon, ListTodoIcon, PlusIcon, Trash2Icon, TreeStructureIcon } from "~/components/icons";
import { Button } from "~/components/ui/button";
import { Spinner } from "~/components/ui/primitives";
import { useT } from "~/i18n";
import { actions } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { RunView } from "./RunView";
import { blankTemplate, TemplateEditor } from "./TemplateEditor";

export function useWorkflowsLoaded() {
  const loaded = useWorkflows((s) => s.loaded);
  useEffect(() => {
    if (!loaded) void workflowActions.load();
  }, [loaded]);
  return loaded;
}

export function WorkflowView({ runId, templateId }: { runId: string | null; templateId: string | null }) {
  const t = useT();
  const loaded = useWorkflowsLoaded();
  const run = useWorkflows((s) => (runId ? s.runs[runId] : undefined));
  const fresh = useMemo(() => blankTemplate(t("workflow.untitled")), [templateId, t]);
  useEffect(() => {
    if (runId && loaded && !run) void workflowActions.get(runId);
  }, [runId, loaded, run]);
  if (!loaded) return <Spinner className="m-auto size-5" />;
  if (runId) return run ? <RunView key={run.id} run={run} /> : <p className="m-auto text-sm text-muted-foreground">{t("workflow.missing")}</p>;
  if (templateId === "new") return <TemplateEditor key="new" initial={fresh} />;
  if (templateId) return <SavedTemplate key={templateId} id={templateId} />;
  return <TemplateList />;
}

function SavedTemplate({ id }: { id: string }) {
  const t = useT();
  // Keep the open editor mounted if another client deletes the template.
  const [initial] = useState(() => useWorkflows.getState().templates.find((x) => x.id === id));
  return initial ? <TemplateEditor initial={initial} /> : <p className="m-auto text-sm text-muted-foreground">{t("workflow.missing")}</p>;
}

function TemplateList() {
  const t = useT();
  const templates = useWorkflows((s) => s.templates);
  const { runs, before, loading } = useWorkflows();
  const history = Object.values(runs).sort((a, b) => b.createdAt - a.createdAt);
  const create = () => actions.navigate({ view: "workflow", runId: null, templateId: "new" });
  if (!templates.length && !history.length) {
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto p-6">
        <div className="m-auto flex w-full max-w-md flex-col items-center gap-4 text-center">
          <div className="mb-1 flex items-center gap-2.5" aria-hidden>
            <ListTodoIcon className="size-12 rounded-2xl bg-primary/10 p-3 text-primary" />
            <ArrowRightIcon className="size-4 text-muted-foreground/60" />
            <BotIcon className="size-12 rounded-2xl bg-primary/10 p-3 text-primary" />
            <ArrowRightIcon className="size-4 text-muted-foreground/60" />
            <CircleCheckIcon className="size-12 rounded-2xl bg-success/10 p-3 text-success" />
          </div>
          <h1 className="text-xl font-semibold">{t("workflow.welcome")}</h1>
          <p className="text-sm leading-relaxed text-muted-foreground">{t("workflow.intro")}</p>
          <Button onClick={create}><PlusIcon />{t("workflow.newTemplate")}</Button>
        </div>
      </div>
    );
  }
  return (
    <div className="mx-auto flex min-h-0 w-full max-w-2xl flex-col gap-3 overflow-y-auto p-8">
      <div className="flex items-center gap-2">
        <TreeStructureIcon className="size-5 text-muted-foreground" />
        <h1 className="flex-1 text-lg font-semibold">{t("workflow.templates")}</h1>
        <Button size="sm" onClick={create}>
          <PlusIcon />
          {t("workflow.newTemplate")}
        </Button>
      </div>
      {templates.length ? null : <p className="text-sm text-muted-foreground">{t("workflow.noTemplates")}</p>}
      {templates.map((template) => (
        <div key={template.id} className="flex items-center gap-3 rounded-xl border bg-card px-4 py-3">
          <button type="button" className="min-w-0 flex-1 text-start" onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: template.id })}>
            <div className="truncate text-sm font-medium">{template.name}</div>
            <div className="truncate text-xs text-muted-foreground">{template.steps.map((s) => s.title).join(" → ")}</div>
          </button>
          <Button size="icon-sm" variant="ghost-muted" aria-label={t("workflow.deleteTemplate")} onClick={() => void workflowActions.deleteTemplate(template.id)}>
            <Trash2Icon />
          </Button>
        </div>
      ))}
      {history.length > 0 ? <h2 className="mt-4 text-sm font-semibold">{t("git.history")}</h2> : null}
      {history.map((run) => (
        <button key={run.id} type="button" className="flex shrink-0 items-center gap-3 rounded-lg border px-4 py-3 text-start hover:bg-muted"
          onClick={() => actions.navigate({ view: "workflow", runId: run.id, templateId: null })}>
          <span className="min-w-0 flex-1">
            <span className="block truncate text-sm font-medium">{run.template.name}</span>
            <span className="block truncate text-xs text-muted-foreground">{run.task || run.cwd}</span>
          </span>
          {run.archived ? <span className="text-xs">{t("sidebar.archived")}</span> : null}
          <time className="text-xs text-muted-foreground">{new Date(run.createdAt).toLocaleString()}</time>
        </button>
      ))}
      {before ? <Button disabled={loading} variant="outline" onClick={() => void workflowActions.load(true)}>{t("files.more")}</Button> : null}
    </div>
  );
}
