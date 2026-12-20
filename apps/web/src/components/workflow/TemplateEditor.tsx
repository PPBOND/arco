import { useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { ConfigOption } from "~/api/bindings/ConfigOption";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { ArcoMark } from "~/components/ArcoMark";
import {
  ArrowLeftIcon, ArrowRightIcon, BotIcon, CircleCheckIcon, BrainIcon, ChevronDownIcon, CornerDownRightIcon,
  ExternalLinkIcon, GitBranchIcon, HandIcon, PencilIcon, PlayIcon, PlusIcon,
  SlidersHorizontalIcon, Trash2Icon, Undo2Icon, XIcon,
} from "~/components/icons";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/overlay";
import { Button } from "~/components/ui/button";
import { Label, Switch, Textarea } from "~/components/ui/primitives";
import { Segmented } from "~/components/ui/segmented";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { workflowActions } from "~/state/workflows";
import { optionLabels, WorkflowCanvas, WorkflowMark } from "./WorkflowCanvas";

/** Google does not allow orchestrators to dispatch tasks to Antigravity under consumer sign-in. */
const POLICY_AGENT = "antigravity";
const LIMITS = [0, 1, 2, 3, 5, 10, 20];

function newId(prefix: string) {
  return `${prefix}-${Date.now().toString(36)}${Math.random().toString(36).slice(2, 5)}`;
}

export function blankTemplate(name: string): WorkflowTemplate {
  return { id: newId("wf"), name, start: [], steps: [], updatedAt: 0 };
}

function newStep(kind: WorkflowStep["kind"], agentId: string | null, title: string): WorkflowStep {
  return {
    id: newId("s"),
    title,
    kind,
    prompt: "",
    agentId: kind === "agent" ? agentId : null,
    options: {},
    next: [],
    sendBack: [],
    sendBackLimit: 3,
    carryFeedback: true,
    x: 0,
    y: 0,
  };
}

/** Steps that lead to `id`, directly or through other steps. Only these can receive its send-backs. */
function ancestors(steps: WorkflowStep[], id: string) {
  const found = new Set<string>();
  const pending = [id];
  while (pending.length) {
    const current = pending.pop()!;
    for (const s of steps) {
      if (s.next.includes(current) && !found.has(s.id)) {
        found.add(s.id);
        pending.push(s.id);
      }
    }
  }
  return found;
}

export function TemplateEditor({ initial }: { initial: WorkflowTemplate }) {
  const t = useT();
  const agents = useStore((s) => s.agents).filter((a) => a.installed && a.id !== POLICY_AGENT);
  const [template, setTemplate] = useState(initial);
  const [selected, setSelected] = useState<string | null>(() =>
    window.matchMedia("(min-width: 1080px)").matches ? initial.steps[0]?.id ?? null : null,
  );
  const [starting, setStarting] = useState(false);
  const steps = template.steps;
  const step = steps.find((s) => s.id === selected) ?? null;
  const defaultAgent = agents[0]?.id ?? null;

  const update = (change: (steps: WorkflowStep[]) => WorkflowStep[]) => setTemplate((tpl) => ({ ...tpl, steps: change(tpl.steps) }));
  const patch = (id: string, fields: Partial<WorkflowStep>) => update((all) => all.map((s) => (s.id === id ? { ...s, ...fields } : s)));

  const applyStarter = (parallel: boolean) => {
    if (steps.length) return;
    const first = newStep("agent", defaultAgent, t(parallel ? "workflow.codeReview" : "workflow.diagnose"));
    const second = newStep("agent", defaultAgent, t(parallel ? "workflow.testReview" : "workflow.fix"));
    const approval = newStep("human", null, t("workflow.approval"));
    first.prompt = t(parallel ? "workflow.codePrompt" : "workflow.diagnosePrompt");
    second.prompt = t(parallel ? "workflow.testPrompt" : "workflow.fixPrompt");
    approval.prompt = t("workflow.approvalPrompt");
    first.next = [parallel ? approval.id : second.id];
    second.next = [approval.id];
    approval.sendBack = parallel ? [first.id, second.id] : [second.id];
    const name = !template.name.trim() || template.name === t("workflow.untitled")
      ? t(parallel ? "workflow.reviewFlow" : "workflow.fixFlow")
      : template.name;
    setTemplate({ ...template, name, start: [], steps: [first, second, approval] });
    setSelected(first.id);
  };

  /** A new step after the selected one: it takes over the selected step's next steps. */
  const addAfter = (kind: WorkflowStep["kind"]) => {
    const created = newStep(kind, defaultAgent, kind === "human" ? t("workflow.humanStep") : t("workflow.newStep"));
    update((all) => {
      const anchor = all.find((s) => s.id === selected);
      if (!anchor) return [...all, created];
      created.next = anchor.next;
      return [...all.map((s) => (s.id === anchor.id ? { ...s, next: [created.id] } : s)), created];
    });
    setSelected(created.id);
  };

  /** A new step beside `id`: same steps before and after, so both run at once. */
  const addBeside = (id: string) => {
    const anchor = steps.find((s) => s.id === id);
    if (!anchor) return;
    const created = { ...newStep("agent", anchor.agentId ?? defaultAgent, t("workflow.parallelStep")), next: [...anchor.next], options: { ...anchor.options } };
    update((all) => [...all.map((s) => (s.next.includes(id) ? { ...s, next: [...s.next, created.id] } : s)), created]);
    setSelected(created.id);
  };

  /** Removing a step keeps a chain connected: a lone predecessor takes over its next steps. */
  const remove = (id: string) => {
    const gone = steps.find((s) => s.id === id);
    if (!gone) return;
    update((all) =>
      all
        .filter((s) => s.id !== id)
        .map((s) => {
          const at = s.next.indexOf(id);
          const next = at < 0 ? s.next : s.next.length === 1 ? gone.next : s.next.filter((n) => n !== id);
          return { ...s, next, sendBack: s.sendBack.filter((b) => b !== id) };
        }),
    );
    setSelected(null);
  };

  const current = useRef(template);
  useEffect(() => { current.current = template; }, [template]);
  const save = async (navigate = true) => {
    const saved = await workflowActions.saveTemplate(template);
    if (!saved) return null;
    setTemplate((draft) => draft.id === template.id && draft.updatedAt === template.updatedAt
      ? { ...draft, updatedAt: saved.updatedAt }
      : draft);
    if (current.current !== template) return null;
    if (navigate) {
      actions.navigate({ view: "workflow", runId: null, templateId: saved.id }, true);
    }
    return saved;
  };

  return (
    <div className="wf-board flex-col">
        <div className="wf-toolbar">
          <Button variant="ghost-muted" size="icon-xs" aria-label={t("workflow.templates")} onClick={() => actions.navigate({ view: "workflow", templateId: null, runId: null })}><ArrowLeftIcon /></Button>
          <ArcoMark className="size-6" />
          <input value={template.name} onChange={(e) => setTemplate({ ...template, name: e.target.value })} className="h-7 min-w-16 flex-1 truncate px-1 font-semibold" aria-label={t("workflow.name")} />
          {steps.length > 0 && <>
            <i />
            <Button size="xs" variant="ghost" onClick={() => addAfter("agent")}>
              <PlusIcon />
              {t("workflow.addAgentStep")}
            </Button>
            <Button size="xs" variant="ghost" onClick={() => addAfter("human")}>
              <PlusIcon />
              {t("workflow.addHumanStep")}
            </Button>
            {step && <Button size="xs" variant="ghost" onClick={() => addBeside(step.id)}><GitBranchIcon />{t("workflow.parallelStep")}</Button>}
            <i />
            <Button size="xs" className="wf-save" variant="ghost" onClick={() => void save()}>{t("common.save")}</Button>
            <Button size="xs" className="wf-play" onClick={() => setStarting(true)}>
              <PlayIcon />
              {t("workflow.run")}
            </Button>
          </>}
        </div>
      <div className="relative flex min-h-0 min-w-0 flex-1 gap-3">
        {starting ? <StartPanel template={template} save={save} onClose={() => setStarting(false)} /> : null}
        <div className="relative min-h-0 min-w-0 flex-1 overflow-auto">
          {steps.length ? (
            <WorkflowCanvas steps={steps} selectedId={selected} onSelect={setSelected} onAddBeside={addBeside} />
          ) : (
            <div className="mx-auto mt-10 flex w-full max-w-md flex-col gap-3 px-4 pb-6">
              <h2 className="text-base font-semibold">{t("workflow.emptyTemplate")}</h2>
              {([
                { title: "workflow.addAgentStep", hint: "workflow.agentHint", icon: BotIcon, tone: "bg-primary/10 text-primary", select: () => addAfter("agent") },
                { title: "workflow.addHumanStep", hint: "workflow.humanHint", icon: HandIcon, tone: "bg-warning/10 text-warning", select: () => addAfter("human") },
                { title: "workflow.fixFlow", hint: "workflow.fixHint", icon: CircleCheckIcon, tone: "bg-success/10 text-success", select: () => applyStarter(false) },
                { title: "workflow.reviewFlow", hint: "workflow.reviewHint", icon: GitBranchIcon, tone: "bg-primary/10 text-primary", select: () => applyStarter(true) },
              ] as const).map(({ title, hint, icon: Icon, tone, select }) => (
                <div key={title}>
                  {title === "workflow.fixFlow" && <h3 className="mt-2 mb-3 text-sm font-semibold">{t("workflow.starters")}</h3>}
                  <button type="button" onClick={select}
                    className="flex w-full cursor-pointer items-center gap-3 rounded-2xl border bg-card p-4 text-start hover:border-primary focus-visible:ring-2 focus-visible:ring-primary">
                    <Icon className={cn("size-10 shrink-0 rounded-xl p-2.5", tone)} />
                    <span className="min-w-0 flex-1">
                      <span className="block text-sm font-medium">{t(title)}</span>
                      <span className="mt-1 block text-xs text-muted-foreground">{t(hint)}</span>
                    </span>
                    <ArrowRightIcon className="size-4 text-muted-foreground" />
                  </button>
                </div>
              ))}
            </div>
          )}
        </div>
        {step ? <StepInspector key={step.id} step={step} steps={steps} agents={agents} close={() => setSelected(null)} patch={(f) => patch(step.id, f)} remove={() => remove(step.id)} /> : null}
      </div>
    </div>
  );
}

function StepInspector({
  close,
  step,
  steps,
  agents,
  patch,
  remove,
}: {
  close: () => void;
  step: WorkflowStep;
  steps: WorkflowStep[];
  agents: { id: string; name: string }[];
  patch: (fields: Partial<WorkflowStep>) => void;
  remove: () => void;
}) {
  const t = useT();
  const [options, setOptions] = useState<ConfigOption[]>([]);
  useEffect(() => {
    setOptions([]);
    if (step.kind !== "agent" || !step.agentId) return;
    let live = true;
    void client()
      .request("agents.options", { agentId: step.agentId })
      .then((result) => live && setOptions(result.options.filter((o) => o.category === "model" || o.category === "thought_level")))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [step.agentId, step.kind]);
  const others = steps.filter((s) => s.id !== step.id);
  const earlier = useMemo(() => ancestors(steps, step.id), [steps, step.id]);
  // Antigravity is excluded from the list; explain why only to people who have it installed.
  const policyAgent = useStore((s) => s.agents.some((a) => a.installed && a.id === POLICY_AGENT));
  const toggle = (list: string[], id: string) => (list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);

const titleRef = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState<string | null>(null);
  const hint = t(step.kind === "human" ? "workflow.questionHint" : "workflow.promptHint");
  const example = t(step.kind === "human" ? "workflow.questionExample" : "workflow.promptExample");
  const task = t(step.kind === "human" ? "workflow.question" : "workflow.task");
  const parent = steps.find((s) => s.next.includes(step.id));
  const siblings = parent ? steps.filter((s) => parent.next.includes(s.id)) : steps.filter((s) => !steps.some((p) => p.next.includes(s.id)));
  const model = options.find((o) => o.category === "model");

  function choice(option: ConfigOption) {
    const selected = step.options[option.id] ?? option.currentValue;
    return (
      <select aria-label={option.name} value={selected} title={option.choices.find((item) => item.value === selected)?.name ?? selected}
        onChange={(e) => patch({ options: { ...step.options, [option.id]: e.target.value } })}>
        {!option.choices.some((c) => c.value === selected) && (
          <option disabled value={selected}>{!selected ? t("settings.fontScale.default") : option.category === "model" ? optionLabels(step).model : selected}</option>
        )}
        {option.choices.map((c) => <option key={c.value} value={c.value}>{c.name}</option>)}
      </select>
    );
  }

  return (
    <aside className="wf-inspector" aria-label={t("workflow.properties")}>
      <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <SlidersHorizontalIcon className="size-4" />
        <span className="min-w-0 flex-1 truncate font-medium">{t("workflow.properties")}</span>
        {siblings.length > 1 && <span className="tabular-nums">{t("workflow.branch")} {siblings.indexOf(step) + 1} / {siblings.length}</span>}
        <Button size="icon-xs" variant="ghost-muted" aria-label={t("common.close")} onClick={close}><XIcon /></Button>
      </div>
      <div className="wf-title">
        <input ref={titleRef} aria-label={t("workflow.stepTitle")} placeholder={t("workflow.stepTitle")}
          value={step.title} onChange={(e) => patch({ title: e.target.value })} />
        <Button size="icon-xs" variant="ghost-muted" title={t("thread.rename")} aria-label={t("thread.rename")}
          onClick={() => { titleRef.current?.focus(); titleRef.current?.select(); }}><PencilIcon /></Button>
      </div>
      <Segmented
        label={t("workflow.role")}
        className="rounded-xl bg-muted p-[3px]"
        value={step.kind}
        options={[
          { value: "agent", label: t("workflow.agentStep"), icon: BotIcon },
          { value: "human", label: t("workflow.humanStep"), icon: HandIcon },
        ]}
        onChange={(kind) => {
          if (kind !== step.kind) patch({ kind, agentId: kind === "agent" ? (agents[0]?.id ?? null) : null, options: {} });
        }}
      />
      <section>
        <div className="wf-caption">
          <label htmlFor="workflow-task">{task}</label>
          <button className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] font-medium text-primary hover:underline"
            type="button" onClick={() => setDraft(step.prompt)}>
            <ExternalLinkIcon className="size-3.5" />{t("workflow.expandPrompt")}
          </button>
        </div>
        <p id="workflow-task-hint" className="mb-2 text-xs leading-relaxed text-muted-foreground">{hint}</p>
        <textarea aria-describedby="workflow-task-hint" placeholder={example} className="wf-prompt" id="workflow-task" rows={3} value={step.prompt} onChange={(e) => patch({ prompt: e.target.value })} />
        <Dialog open={draft !== null} onOpenChange={(open) => { if (!open) setDraft(null); }}>
          <DialogPopup className="max-w-xl">
            <div className="flex flex-col gap-4 p-5">
              <DialogTitle className="truncate pe-8">{task} · {step.title}</DialogTitle>
              <p className="text-xs text-muted-foreground">{hint}</p>
              <Textarea autoFocus placeholder={example} aria-label={task} className="h-[45dvh] resize-none font-sans text-sm leading-relaxed sm:text-sm" value={draft ?? ""} onChange={(e) => setDraft(e.target.value)} />
              <div className="flex justify-end gap-2">
                <Button variant="ghost" onClick={() => setDraft(null)}>{t("common.cancel")}</Button>
                <Button onClick={() => { if (draft !== null) patch({ prompt: draft }); setDraft(null); }}>{t("workflow.applyPrompt")}</Button>
              </div>
            </div>
          </DialogPopup>
        </Dialog>
      </section>
      {step.kind === "agent" && (
        <section>
          <h3 className="wf-caption">{t("workflow.execution")}</h3>
          <div className="wf-group">
            <div className="wf-field">
              <WorkflowMark agent={step.agentId || "bot"} />
              <select className="wf-agent" aria-label={t("workflow.agent")} value={step.agentId ?? ""}
                onChange={(e) => { setOptions([]); patch({ agentId: e.target.value, options: {} }); }}>
                {!step.agentId && <option disabled value="">{t("workflow.agent")}</option>}
                {step.agentId && !agents.some((a) => a.id === step.agentId) && <option value={step.agentId}>{step.agentId}</option>}
                {agents.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
              </select>
              {model ? choice(model) : <span className="max-w-1/2 truncate text-xs text-muted-foreground">{step.options.model}</span>}
            </div>
            {options.filter((o) => o !== model).map((o) => (
              <label key={o.id} className="wf-field">
                <BrainIcon className="size-4 text-muted-foreground" />
                {o.category === "thought_level" ? t("workflow.effort") : o.name}
                {choice(o)}
              </label>
            ))}
          </div>
          {policyAgent && <p className="mt-2 text-[11px] leading-relaxed text-muted-foreground">{t("workflow.antigravityNote")}</p>}
        </section>
      )}
      <section>
        <h3 className="wf-caption">{t("workflow.routing")}</h3>
        <div className="wf-group">
          <CheckList steps={others.filter((s) => !earlier.has(s.id))} chosen={step.next} onToggle={(id) => patch({ next: toggle(step.next, id) })} />
          <CheckList back steps={others.filter((s) => earlier.has(s.id) || step.sendBack.includes(s.id))} chosen={step.sendBack} onToggle={(id) => patch({ sendBack: toggle(step.sendBack, id) })} />
          {step.sendBack.length > 0 && (
            <>
              <label className="wf-field">
                {t("workflow.sendBackLimit")}
                <select value={step.sendBackLimit} onChange={(e) => patch({ sendBackLimit: Number(e.target.value) })}>
                  {LIMITS.map((n) => <option key={n} value={n}>{n}</option>)}
                </select>
              </label>
              {step.kind === "agent" && (
                <Label className="wf-field justify-between">
                  {t("workflow.carryFeedback")}
                  <Switch checked={step.carryFeedback} onCheckedChange={(carryFeedback) => patch({ carryFeedback })} />
                </Label>
              )}
            </>
          )}
        </div>
        {step.kind === "agent" && step.sendBack.length > 0 && <p className="mt-2 text-[11px] leading-relaxed text-muted-foreground">{t("workflow.sendBackHint")}</p>}
      </section>
      <Button className="self-end hover:text-destructive-foreground" variant="ghost-muted" size="xs" onClick={remove}>
        <Trash2Icon />{t("workflow.deleteStep")}
      </Button>
    </aside>
  );
}

function CheckList({ back, steps, chosen, onToggle }: { back?: boolean; steps: WorkflowStep[]; chosen: string[]; onToggle: (id: string) => void }) {
  const t = useT();
  const title = t(back ? "workflow.sendBackTargets" : "workflow.onComplete");
  const names = chosen.map((id) => steps.find((s) => s.id === id)?.title || id);
  const summary = names.length > 1
    ? back ? t("workflow.sendsBackTo", { n: names.length }) : `${t("workflow.parallel")} × ${names.length}`
    : names[0] ?? t(back ? "workflow.unset" : "workflow.end");
  const row = (
    <>
      {back ? <Undo2Icon className="size-4 text-destructive" /> : <CornerDownRightIcon className="size-4 text-primary" />}
      <span>{title}</span>
      <span className={cn("ms-auto min-w-0 truncate text-xs font-medium", !names.length ? "text-muted-foreground" : back ? "text-destructive-foreground" : "text-primary")}
        title={names.join("、")}>{summary}</span>
      {!!steps.length && <ChevronDownIcon className="size-3.5 shrink-0 text-muted-foreground" />}
    </>
  );
  if (!steps.length) return <div className="wf-field">{row}</div>;
  return (
    <details>
      <summary className="wf-field">{row}</summary>
      <div className="px-3 pb-2">
        {!back && <p className="mb-1 text-[11px] text-muted-foreground">{t("workflow.nextSteps")}</p>}
        {steps.map((s) => (
          <label key={s.id} className="flex min-h-8 cursor-pointer items-center justify-between gap-2 rounded-lg px-1 hover:bg-muted">
            <span className="min-w-0 truncate" title={s.title}>{s.title || s.id}</span>
            <input className="size-4 shrink-0 cursor-pointer accent-primary" type="checkbox" checked={chosen.includes(s.id)} onChange={() => onToggle(s.id)} />
          </label>
        ))}
      </div>
    </details>
  );
}

/** A pair can overlap when neither step depends on the other. */
function parallelTitles(steps: WorkflowStep[]) {
  const agents = steps.filter((s) => s.kind === "agent").map((s) => ({ ...s, before: ancestors(steps, s.id) }));
  return agents.filter((a) => agents.some((b) => a.id !== b.id && !a.before.has(b.id) && !b.before.has(a.id))).map((s) => s.title);
}

function StartPanel({ template, save, onClose }: { template: WorkflowTemplate; save: (navigate: boolean) => Promise<WorkflowTemplate | null>; onClose: () => void }) {
  const t = useT();
  const projects = useStore((s) => s.projects).filter((p) => p.exists && !p.hidden);
  const remote = useStore((s) => s.app?.remoteClient ?? true);
  const [cwd, setCwd] = useState(projects[0]?.path ?? "");
  const [task, setTask] = useState("");
  const [isolate, setIsolate] = useState(false);
  const parallel = useMemo(() => parallelTitles(template.steps), [template.steps]);
  const [busy, setBusy] = useState(false);
  const live = useRef(true);
  useEffect(() => {
    live.current = true;
    return () => { live.current = false; };
  }, []);
  const start = async () => {
    if (busy) return;
    setBusy(true);
    try {
      const saved = await save(false);
      if (!saved || !live.current) return;
      const run = await workflowActions.start(saved, cwd, task, isolate && !remote && parallel.length > 0);
      if (run && live.current) actions.navigate({ view: "workflow", runId: run.id, templateId: null });
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className="absolute top-0 right-0 z-30 flex max-h-full w-80 max-w-full flex-col gap-3 overflow-auto rounded-[20px] border bg-popover p-4 text-sm shadow-lg">
      <Label className="flex flex-col gap-1.5">
        {t("workflow.project")}
        <select className="h-8 rounded-md border bg-popover px-2" value={cwd} onChange={(e) => setCwd(e.target.value)}>
          {!projects.length && <option disabled value="">{t("sidebar.noProjects")}</option>}
          {projects.map((p) => (
            <option key={p.path} value={p.path}>{p.name}</option>
          ))}
        </select>
      </Label>
      <Label className="flex flex-col gap-1.5">
        {t("workflow.runTask")}
        <span className="text-xs text-muted-foreground">{t("workflow.runHint")}</span>
        <Textarea rows={3} value={task} onChange={(e) => setTask(e.target.value)} />
      </Label>
      {parallel.length && !remote ? (
        <Label className="flex items-start justify-between gap-2">
          <span>
            {t("workflow.isolate")}
            <span className="block text-[11px] text-muted-foreground">{parallel.join("、")}</span>
          </span>
          <Switch checked={isolate} onCheckedChange={setIsolate} />
        </Label>
      ) : null}
      <div className="flex justify-end gap-2">
        <Button size="sm" variant="ghost" onClick={onClose}>{t("common.cancel")}</Button>
        <Button size="sm" disabled={!cwd || !projects.some((p) => p.path === cwd) || busy} onClick={() => void start()}>{t("workflow.run")}</Button>
      </div>
    </div>
  );
}
