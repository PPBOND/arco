import { useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import { MAX_SEND_BACK_LIMIT } from "~/api/protocol";
import type { ConfigOption } from "~/api/bindings/ConfigOption";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { ArcoMark } from "~/components/ArcoMark";
import { isAccessOption, isDangerChoice, localizeOption } from "~/components/chat/composerOptions";
import {
  ArrowLeftIcon, ArrowRightIcon, BotIcon, CircleCheckIcon, BrainIcon, ChevronDownIcon, CornerDownRightIcon,
  ExternalLinkIcon, GitBranchIcon, HandIcon, LayersIcon, LockIcon, PencilIcon, PlayIcon, PlusIcon,
  SlidersHorizontalIcon, Trash2Icon, Undo2Icon, XIcon,
} from "~/components/icons";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/overlay";
import { Button } from "~/components/ui/button";
import { Label, Switch, Textarea } from "~/components/ui/primitives";
import { Segmented } from "~/components/ui/segmented";
import { useT } from "~/i18n";
import { harnessOf } from "~/lib/agents";
import { cn } from "~/lib/utils";
import { actions, useFullAccess, useStore } from "~/state/store";
import { toast } from "~/state/toast";
import { workflowActions } from "~/state/workflows";
import { optionLabels, WorkflowCanvas, WorkflowMark } from "./WorkflowCanvas";
import { blankTeam } from "./team";
import { TeamEditor } from "./TeamEditor";
import { TeamStartPanel } from "./TeamStart";

/** Google does not allow orchestrators to dispatch tasks to Antigravity under consumer sign-in. */
const POLICY_AGENT = "antigravity";
type Panel = "settings" | "model" | "prompt";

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
  const agents = useStore((s) => s.agents).filter((a) => a.installed && harnessOf(a.id) !== POLICY_AGENT);
  const [template, setTemplate] = useState(initial);
  const [removed, setRemoved] = useState<{ id: string; template: WorkflowTemplate } | null>(null);
  const [selected, setSelected] = useState<string | null>(initial.steps[0]?.id ?? null);
  const [panel, setPanel] = useState<Panel | null>(null);
  const trigger = useRef<HTMLElement | null>(null);
  const openQuick = (id: string, mode: Exclude<Panel, "settings">) => {
    trigger.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    trigger.current?.blur();
    setSelected(id);
    setPanel(mode);
  };
  const closePanel = () => {
    setPanel(null);
    if (panel !== "settings") requestAnimationFrame(() => trigger.current?.focus({ preventScroll: true }));
  };
  const [starting, setStarting] = useState(false);
  const steps = template.steps;
  const step = steps.find((s) => s.id === selected) ?? null;
  const defaultAgent = agents[0]?.id ?? null;

  const update = (change: (steps: WorkflowStep[]) => WorkflowStep[]) => setTemplate((tpl) => ({ ...tpl, steps: change(tpl.steps) }));
  const patch = (id: string, fields: Partial<WorkflowStep>) => update((all) => all.map((s) => (s.id === id ? { ...s, ...fields } : s)));
  const connect = (from: string, to: string, back: boolean) => {
    const source = steps.find((s) => s.id === from);
    if (!source || !steps.some((s) => s.id === to)) return;
    const field = back ? "sendBack" : "next";
    const list = source[field];
    const unlink = list.includes(to);
    if (from === to || (!unlink && ancestors(steps, from).has(to) !== back)) {
      toast.error(t("workflow.invalidLink"));
      return;
    }
    const next = steps.map((s) => s !== source ? s : { ...s, [field]: unlink ? list.filter((id) => id !== to) : [...list, to] });
    if (!back && unlink && next.some((s) => {
      if (!s.sendBack.length) return false;
      const earlier = ancestors(next, s.id);
      return s.sendBack.some((id) => !earlier.has(id));
    })) {
      toast.error(t("workflow.invalidLink"));
      return;
    }
    setRemoved(null);
    setTemplate({ ...template, steps: next, start: back ? template.start : [] });
    setSelected(from);
  };

  const applyStarter = (parallel: boolean) => {
    if (steps.length) return;
    setRemoved(null);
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
  const addAfter = (kind: WorkflowStep["kind"], id = selected) => {
    setRemoved(null);
    const provider = steps.find((s) => s.id === id)?.agentId ?? defaultAgent;
    const created = newStep(kind, provider, kind === "human" ? t("workflow.humanStep") : t("workflow.newStep"));
    update((all) => {
      const anchor = all.find((s) => s.id === id);
      if (!anchor) return [...all, created];
      created.next = anchor.next;
      return [...all.map((s) => (s.id === anchor.id ? { ...s, next: [created.id] } : s)), created];
    });
    setSelected(created.id);
  };

  /** A new step beside `id`: same steps before and after, so both run at once. */
  const addBeside = (id: string, left = false) => {
    const anchor = steps.find((s) => s.id === id);
    if (!anchor) return;
    const created = { ...newStep("agent", anchor.agentId ?? defaultAgent, t("workflow.parallelStep")), next: [...anchor.next], options: { ...anchor.options } };
    const next = steps.map((s) => (s.next.includes(id) ? { ...s, next: [...s.next, created.id] } : s));
    next.splice(steps.indexOf(anchor) + Number(!left), 0, created);
    setRemoved(null);
    setTemplate({ ...template, steps: next, start: [] });
    setSelected(created.id);
  };

  /** Removing a step keeps a chain connected: a lone predecessor takes over its next steps. */
  const remove = (id: string) => {
    const gone = steps.find((s) => s.id === id);
    if (!gone) return;
    setRemoved({ id, template });
    const remaining = steps
        .filter((s) => s.id !== id)
        .map((s) => {
          const at = s.next.indexOf(id);
          const next = at < 0 ? s.next : s.next.length === 1 ? gone.next : s.next.filter((n) => n !== id);
          return { ...s, next, sendBack: s.sendBack.filter((b) => b !== id) };
        });
    for (const s of remaining) {
      if (!s.sendBack.length) continue;
      const earlier = ancestors(remaining, s.id);
      s.sendBack = s.sendBack.filter((target) => earlier.has(target));
    }
    setTemplate({ ...template, start: [], steps: remaining });
    setPanel(null);
    setSelected(null);
  };

  const undoRemove = () => {
    if (!removed) return;
    const current = new Map(steps.map((s) => [s.id, s]));
    const restored = removed.template.steps.map((s) => ({ ...(current.get(s.id) ?? s), next: s.next, sendBack: s.sendBack }));
    setTemplate({ ...template, steps: restored, start: removed.template.start });
    setSelected(removed.id);
    setRemoved(null);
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

  // A team has no graph to draw: its roles have their own editor.
  if (template.team) return <TeamEditor initial={template} />;

  return (
    <div className="wf-board flex-col">
        <div className="wf-toolbar">
          <Button variant="ghost-muted" size="icon-xs" aria-label={t("workflow.templates")} onClick={() => actions.navigate({ view: "workflow", templateId: null, runId: null })}><ArrowLeftIcon /></Button>
          <ArcoMark className="size-6" />
          <input value={template.name} onChange={(e) => setTemplate({ ...template, name: e.target.value })} className="h-7 min-w-16 flex-1 truncate px-1 font-semibold" aria-label={t("workflow.name")} />
          {removed && <Button size="icon-xs" variant="ghost" title={t("common.undo")} aria-label={t("common.undo")} onClick={undoRemove}><Undo2Icon /></Button>}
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
            {step && <Button size="icon-xs" variant="ghost" aria-label={t("workflow.properties")} title={t("workflow.properties")}
              aria-pressed={panel === "settings"} onClick={() => setPanel(panel ? null : "settings")}><SlidersHorizontalIcon /></Button>}
            <Button size="xs" variant="ghost" onClick={() => update((all) => all.map((s) => ({ ...s, x: 0, y: 0 })))}>{t("workflow.arrange")}</Button>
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
            <WorkflowCanvas steps={steps} selectedId={selected} onSelect={setSelected}
              onLimit={(id, sendBackLimit) => patch(id, { sendBackLimit })}
              edit={{ addBeside, addAfter: (id) => addAfter("agent", id), remove, connect, move: (id, x, y) => patch(id, { x, y }),
                open: openQuick }} />
          ) : (
            <div className="mx-auto mt-10 flex w-full max-w-md flex-col gap-3 px-4 pb-6">
              <h2 className="text-base font-semibold">{t("workflow.emptyTemplate")}</h2>
              {([
                { title: "workflow.addAgentStep", hint: "workflow.agentHint", icon: BotIcon, tone: "bg-primary/10 text-primary", select: () => addAfter("agent") },
                { title: "workflow.addHumanStep", hint: "workflow.humanHint", icon: HandIcon, tone: "bg-warning/10 text-warning", select: () => addAfter("human") },
                { title: "team.starter", hint: "team.starterHint", icon: LayersIcon, tone: "bg-primary/10 text-primary", select: () => setTemplate(blankTeam(t, defaultAgent)) },
                { title: "workflow.fixFlow", hint: "workflow.fixHint", icon: CircleCheckIcon, tone: "bg-success/10 text-success", select: () => applyStarter(false) },
                { title: "workflow.reviewFlow", hint: "workflow.reviewHint", icon: GitBranchIcon, tone: "bg-primary/10 text-primary", select: () => applyStarter(true) },
              ] as const).map(({ title, hint, icon: Icon, tone, select }) => (
                <div key={title}>
                  {title === "team.starter" && <h3 className="mt-2 mb-3 text-sm font-semibold">{t("workflow.starters")}</h3>}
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
        {step && panel ? <StepInspector key={step.id + panel + step.agentId} panel={panel} step={step} steps={steps} agents={agents}
          close={closePanel} patch={(f) => patch(step.id, f)} connect={(id, back) => connect(step.id, id, back)} remove={() => remove(step.id)} /> : null}
      </div>
    </div>
  );
}

function StepInspector({
  panel, connect,
  close,
  step,
  steps,
  agents,
  patch,
  remove,
}: {
  panel: Panel;
  connect: (id: string, back: boolean) => void;
  close: () => void;
  step: WorkflowStep;
  steps: WorkflowStep[];
  agents: { id: string; name: string }[];
  patch: (fields: Partial<WorkflowStep>) => void;
  remove: () => void;
}) {
  const t = useT();
  const [options, setOptions] = useState<ConfigOption[]>([]);
  const [load, setLoad] = useState<"prepare" | "retry">();
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    setLoad(undefined);
    if (panel === "prompt" || step.kind !== "agent" || !step.agentId) return;
    let live = true;
    void client()
      .request("agents.options", { agentId: step.agentId, prepare: attempt > 0 })
      .then((result) => {
        if (!live) return;
        setOptions(result.options.filter((o) => o.category === "model" || o.category === "thought_level" || isAccessOption(o)));
        if (result.needsSession) setLoad("prepare");
      })
      .catch(() => { if (live) setLoad("retry"); });
    return () => {
      live = false;
    };
  }, [step.agentId, step.kind, panel, attempt]);
  const others = steps.filter((s) => s.id !== step.id);
  const earlier = useMemo(() => ancestors(steps, step.id), [steps, step.id]);
  // Antigravity is excluded from the list; explain why only to people who have it installed.
  const policyAgent = useStore((s) => s.agents.some((a) => a.installed && harnessOf(a.id) === POLICY_AGENT));
  const titleRef = useRef<HTMLInputElement>(null);
  const [draft, setDraft] = useState<string | null>(panel === "prompt" ? step.prompt : null);
  const dismissPrompt = () => { setDraft(null); if (panel === "prompt") close(); };
  const hint = t(step.kind === "human" ? "workflow.questionHint" : "workflow.promptHint");
  const example = t(step.kind === "human" ? "workflow.questionExample" : "workflow.promptExample");
  const task = t(step.kind === "human" ? "workflow.question" : "workflow.task");
  const parent = steps.find((s) => s.next.includes(step.id));
  const siblings = parent ? steps.filter((s) => parent.next.includes(s.id)) : steps.filter((s) => !steps.some((p) => p.next.includes(s.id)));
  const model = options.find((o) => o.category === "model");

  function choice(option: ConfigOption) {
    const access = isAccessOption(option);
    const alias = step.agentId && harnessOf(step.agentId) === "codex"
      ? option.id === "permissions" ? "sandbox" : option.id === "sandbox" ? "permissions" : undefined
      : undefined;
    const selected = step.options[option.id] ?? (alias && step.options[alias]) ?? (access ? "" : option.currentValue);
    const fallback = option.choices.find((c) => c.value === option.currentValue)?.name;
    const current = option.choices.find((c) => c.value === (selected || option.currentValue));
    return (
      <select aria-label={option.name} value={selected} title={current?.name ?? selected}
        className={access && current && isDangerChoice(option, current) ? "text-warning-foreground!" : undefined}
        onChange={(e) => {
          const options = { ...step.options, [option.id]: e.target.value };
          if (alias) delete options[alias];
          if (access && !e.target.value) delete options[option.id];
          patch({ options });
        }}>
        {access && <option value="">{fallback && `${fallback} · `}{t("settings.fontScale.default")}</option>}
        {(!access || !!selected) && !option.choices.some((c) => c.value === selected) && (
          <option disabled value={selected}>{!selected ? t("settings.fontScale.default") : option.category === "model" ? optionLabels(step).model : selected}</option>
        )}
        {option.choices.map((c) => <option key={c.value} value={c.value}>{c.name}</option>)}
      </select>
    );
  }

  const promptDialog = (
    <Dialog open={draft !== null} onOpenChange={(open) => { if (!open) dismissPrompt(); }}>
      <DialogPopup className="max-w-xl">
        <div className="flex flex-col gap-4 p-5">
          <DialogTitle className="truncate pe-8">{task} · {step.title}</DialogTitle>
          <p className="text-xs text-muted-foreground">{hint}</p>
          <Textarea autoFocus placeholder={example} aria-label={task} className="h-[45dvh] resize-none font-sans text-sm leading-relaxed sm:text-sm" value={draft ?? ""} onChange={(e) => setDraft(e.target.value)} />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={dismissPrompt}>{t("common.cancel")}</Button>
            <Button onClick={() => { if (draft !== null) patch({ prompt: draft }); dismissPrompt(); }}>{t("workflow.applyPrompt")}</Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
  if (panel === "prompt") return promptDialog;
  const body = (
    <aside className={cn("wf-inspector", panel !== "settings" && "wf-quick")} aria-label={t("workflow.properties")}>
      {panel === "settings" && (
      <div className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <SlidersHorizontalIcon className="size-4" />
        <span className="min-w-0 flex-1 truncate font-medium">{t("workflow.properties")}</span>
        {siblings.length > 1 && <span className="tabular-nums">{t("workflow.branch")} {siblings.indexOf(step) + 1} / {siblings.length}</span>}
        <Button size="icon-xs" variant="ghost-muted" aria-label={t("common.close")} onClick={close}><XIcon /></Button>
      </div>
      )}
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
      {panel === "settings" && <section>
        <div className="wf-caption">
          <label htmlFor="workflow-task">{task}</label>
          <button className="inline-flex cursor-pointer items-center gap-1 text-[11.5px] font-medium text-primary hover:underline"
            type="button" onClick={() => setDraft(step.prompt)}>
            <ExternalLinkIcon className="size-3.5" />{t("workflow.expandPrompt")}
          </button>
        </div>
        <p id="workflow-task-hint" className="mb-2 text-xs leading-relaxed text-muted-foreground">{hint}</p>
        <textarea aria-describedby="workflow-task-hint" placeholder={example} className="wf-prompt" id="workflow-task" rows={3} value={step.prompt} onChange={(e) => patch({ prompt: e.target.value })} />
      </section>}
      {panel === "settings" && promptDialog}
      {step.kind === "agent" && (
        <section>
          <h3 className="wf-caption">{t("workflow.execution")}</h3>
          <div className="wf-group">
            <div className="wf-field">
              <WorkflowMark agent={step.agentId || "bot"} />
              <select className="wf-agent" aria-label={t("workflow.agent")} value={step.agentId ?? ""}
                onChange={(e) => patch({ agentId: e.target.value, options: {} })}>
                {!step.agentId && <option disabled value="">{t("workflow.agent")}</option>}
                {step.agentId && !agents.some((a) => a.id === step.agentId) && <option value={step.agentId}>{step.agentId}</option>}
                {agents.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
              </select>
              {model ? choice(model) : <span className="max-w-1/2 truncate text-xs text-muted-foreground">{step.options.model}</span>}
            </div>
            {options.filter((o) => o !== model).map((o) => localizeOption(o, t)).map((o) => (
              <label key={o.id} className="wf-field">
                {o.category === "thought_level" ? <BrainIcon className="size-4 text-muted-foreground" />
                  : o.id === "approvalPolicy" ? <HandIcon className="size-4 text-muted-foreground" />
                  : <LockIcon className="size-4 text-muted-foreground" />}
                {o.category === "thought_level" ? t("workflow.effort") : o.id === "approvalPolicy" ? t("composer.approval")
                  : o.id === "permissions" || o.id === "sandbox" ? t("composer.sandbox") : o.name}
                {choice(o)}
              </label>
            ))}
            {load && <Button size="xs" variant="ghost" onClick={() => setAttempt((n) => n + 1)}>
              {t(load === "retry" ? "common.retry" : "composer.loadOptions")}
            </Button>}
          </div>
          {policyAgent && <p className="mt-2 text-[11px] leading-relaxed text-muted-foreground">{t("workflow.antigravityNote")}</p>}
        </section>
      )}
      {panel !== "model" && <section>
        {panel === "settings" && <h3 className="wf-caption">{t("workflow.routing")}</h3>}
        <div className="wf-group">
          {panel === "settings" && <>
            <CheckList steps={others.filter((s) => !earlier.has(s.id))} chosen={step.next} onToggle={(id) => connect(id, false)} />
            <CheckList back steps={others.filter((s) => earlier.has(s.id) || step.sendBack.includes(s.id))} chosen={step.sendBack} onToggle={(id) => connect(id, true)} />
          </>}
          {step.sendBack.length > 0 && (
            <>
              <label className="wf-field">
                {t("workflow.sendBackLimit")}
                <input type="number" min={0} max={MAX_SEND_BACK_LIMIT} step={1} inputMode="numeric"
                  className="w-16 rounded-lg border bg-card px-2 py-1 text-end tabular-nums"
                  key={step.sendBackLimit} defaultValue={step.sendBackLimit}
                  onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }}
                  onBlur={(e) => {
                    const input = e.currentTarget;
                    if (input.validity.valid && input.value !== "") patch({ sendBackLimit: input.valueAsNumber });
                    else input.value = String(step.sendBackLimit);
                  }} />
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
      </section>}
      {panel === "settings" && <Button className="self-end hover:text-destructive-foreground" variant="ghost-muted" size="xs" onClick={remove}>
        <Trash2Icon />{t("workflow.deleteStep")}
      </Button>}
    </aside>
  );
  if (panel === "settings") return body;

  return <Dialog open onOpenChange={(open) => { if (!open) close(); }}>
    <DialogPopup className="max-w-sm">
      <DialogTitle className="truncate px-5 pt-5 pe-10">{t("workflow.properties")}</DialogTitle>
      {body}
    </DialogPopup>
  </Dialog>;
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

type StartProps = {
  initialRoute?: import("~/api/bindings/TeamRoute").TeamRoute;
  initialMode?: import("~/api/bindings/WorkflowTeamMode").WorkflowTeamMode;
  draftText?: string;
  template: WorkflowTemplate;
  save?: (navigate: boolean) => Promise<WorkflowTemplate | null>;
  initialCwd?: string | null;
  onClose: () => void;
};

/** A team starts from its confirmed preview, never as an ordinary graph. */
export function StartPanel(props: StartProps) {
  return props.template.team ? <TeamStartPanel {...props} /> : <GraphStartPanel {...props} />;
}

function GraphStartPanel({ template, save, initialCwd, onClose }: StartProps) {
  const t = useT();
  const projects = useStore((s) => s.projects).filter((p) => p.exists && !p.hidden);
  const isolates = useFullAccess();
  const [cwd, setCwd] = useState(() => projects.find((p) => p.path === initialCwd)?.path ?? projects[0]?.path ?? "");
  const agents = template.steps.filter((s) => s.kind === "agent");
  const [scope, setScope] = useState(agents[0]?.id ?? "");
  const [drafts, setDrafts] = useState<Map<string,string>>(() => new Map());
  const task = drafts.get(scope) ?? "";
  const addressed = agents.filter((s) => drafts.get(s.id)?.trim());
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
      const saved = save ? await save(false) : template;
      if (!saved || !live.current) return;
      const shared = drafts.get("") ?? "";
      const steps = Object.fromEntries(addressed.map((s) => [s.id, drafts.get(s.id)!]));
      const run = await workflowActions.start(saved, cwd, addressed.length ? {shared: shared || null, steps} : shared, isolate && isolates && parallel.length > 0);
      if (run && live.current) actions.navigate({ view: "workflow", runId: run.id, templateId: null });
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogPopup className="max-w-[30rem]">
        <div className="flex max-h-[85dvh] flex-col gap-4 overflow-auto p-5 text-start text-sm">
          <DialogTitle className="truncate pe-8">{template.name}</DialogTitle>
          <Label className="flex flex-col gap-1.5">
            {t("workflow.project")}
            <select className="h-9 w-full rounded-lg border bg-popover px-2" value={cwd} disabled={busy} onChange={(e) => setCwd(e.target.value)}>
              {!projects.some((p) => p.path === cwd) && <option disabled value={cwd}>{projects.length ? t("workflow.project") : t("sidebar.noProjects")}</option>}
              {projects.map((p) => (
                <option key={p.path} value={p.path}>{p.name}</option>
              ))}
            </select>
            {cwd && <span dir="auto" title={cwd} className="truncate text-xs font-normal text-muted-foreground">{cwd}</span>}
          </Label>
          {agents.length > 0 && <div className="flex flex-col gap-2">
            <label className="text-xs font-medium" htmlFor="step-scope">{t("workflow.runTask")}</label>
            <div className="flex flex-wrap gap-1.5">
              {[...agents.map((s) => [s.id,s.title] as const), ["",t("workflow.everyAgent")] as const].map(([id,name]) =>
                <Button key={id} size="xs" variant={scope === id ? "default" : "outline"} disabled={busy}
                  aria-pressed={id === scope} onClick={() => setScope(id)}>{name}{drafts.get(id)?.trim() ? " •" : ""}</Button>)}
            </div>
            <Textarea id="step-scope" autoFocus rows={3} className="min-h-20 resize-y" disabled={busy} value={task}
              onChange={(e) => setDrafts(new Map(drafts).set(scope,e.target.value))} />
            <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
              <span>{scope ? t("workflow.stepHint") : t("workflow.runHint")}</span>
              {scope && drafts.get("")?.trim() && <span className="rounded-md bg-muted px-2 py-1">{t("workflow.everyAgent")} · {t("workflow.supplemented")}</span>}
            </div>
          </div>}
          {parallel.length && isolates ? (
            <Label className="flex items-center justify-between gap-2 rounded-xl bg-muted/50 p-3">
              <span>
                {t("workflow.isolate")}
                <span className="block text-[11px] text-muted-foreground">{parallel.join("、")}</span>
              </span>
              <Switch disabled={busy} checked={isolate} onCheckedChange={setIsolate} />
            </Label>
          ) : null}
          <div className="flex justify-end gap-2">
            <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
            <Button size="sm" disabled={!cwd || !projects.some((p) => p.path === cwd) || busy} onClick={() => void start()}><PlayIcon />{t("workflow.run")}</Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}
