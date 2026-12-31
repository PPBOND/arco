import { useEffect, useMemo, useRef, useState } from "react";
import { client } from "~/api/client";
import type { WorkflowTeamMember } from "~/api/bindings/WorkflowTeamMember";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import type { TeamPolicy } from "~/api/bindings/TeamPolicy";
import type { TeamRoute } from "~/api/bindings/TeamRoute";
import type { TeamReview } from "~/api/bindings/TeamReview";
import type { WorkflowTeamPreview } from "~/api/bindings/WorkflowTeamPreview";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { ChevronDownIcon, CircleAlertIcon, CircleCheckIcon, GitBranchIcon, LayersIcon, PlayIcon, SearchIcon, TriangleAlertIcon } from "~/components/icons";
import { Dialog, DialogPopup, DialogTitle } from "~/components/ui/overlay";
import { Button } from "~/components/ui/button";
import { Label, Spinner, Textarea } from "~/components/ui/primitives";
import { type MessageKey, useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { ACCESS_TONE, launchModes, previewKey } from "./team";
import { useAgentOptions } from "./agentOptions";
import { optionLabels, WorkflowMark } from "./WorkflowCanvas";

type Check = { state: "checking" } | { state: "ready"; preview: WorkflowTeamPreview; key: string } | { state: "failed"; error: string; upgrade: boolean };

/** Role IDs are user data: "constructor" must not read what every object inherits. */
const ownValue = (record: Record<string, string>, key: string) => (Object.hasOwn(record, key) ? record[key] : undefined);

export function TeamStartPanel({ template, initialCwd, initialMode = "analysis", initialRoute = "adaptive", onClose, onCwd, draftText }: {
  initialRoute?: TeamRoute;
  draftText?: string;
  template: WorkflowTemplate;
  initialCwd?: string | null;
  initialMode?: WorkflowTeamMode;
  onClose: () => void;
  /** The project the user chose for this launch. */
  onCwd?: (cwd: string) => void;
}) {
  const t = useT();
  const projects = useStore((s) => s.projects).filter((p) => p.exists && !p.hidden);
  const [cwd, setCwd] = useState(() => initialCwd || projects[0]?.path || "");
  const [mode, setMode] = useState<WorkflowTeamMode>(initialMode);
  const [route, setRoute] = useState<TeamRoute>(initialRoute);
  const [kind, setKind] = useState<"once" | "until_pass" | "fixed" | "dimensions" | "by_diff">("until_pass");
  const [command, setCommand] = useState("");
  const [briefs, setBriefs] = useState("");
  const [execution, setExecution] = useState<string | null>(null);
  const [rounds, setRounds] = useState("3");
  const [topics, setTopics] = useState("");
  const defaultLimit = template.team!.reviewer.sendBackLimit;
  const [limit, setLimit] = useState(String(defaultLimit));
  const runs = useWorkflows((s) => s.runs);
  const last = useMemo(() => {
    let newest;
    for (const run of Object.values(runs)) {
      if (run.team && run.template.id === template.id && run.template.updatedAt === template.updatedAt &&
        run.cwd === cwd && run.team.mode === mode && (!newest || run.createdAt > newest.createdAt)) newest = run;
    }
    return newest?.team;
  }, [runs, template, cwd, mode]);
  const implementation = mode === "implementation";
  const review: TeamReview = !implementation ? "until_pass" : kind === "fixed" ? { fixed: Number(rounds) }
    : kind === "dimensions" ? { dimensions: topics.split("\n").map((s) => s.trim()).filter(Boolean) } : kind;
  const policy: TeamPolicy = {
    route, review,
    ...(implementation && command.trim() && { check: command.trim() }),
    ...(implementation && route === "direct" && briefs.trim() && { writers: briefs.split("\n").map(s => s.trim()).filter(Boolean) }),
    ...(implementation && kind !== "once" && Number(limit) !== defaultLimit ? { maxRevisions: Number(limit) } : {}),
  };
  const valid = !implementation || ((kind === "once" || (/^\d+$/.test(limit) && Number(limit) <= 100))
    && (kind !== "fixed" || (/^\d+$/.test(rounds) && Number(rounds) > 0 && Number(rounds) <= 100))
    && (kind !== "dimensions" || !!topics.trim()));
  const execute = !!(policy.check || policy.writers);
  const custom = mode === "custom";
  const hasPolicy = execute || route !== "adaptive" || review !== "until_pass" || policy.maxRevisions != null;
  const requested = !custom && hasPolicy ? policy : undefined;
  const [task, setTask] = useState("");
  const [models, setModels] = useState<Record<string, string>>({});
  // Notes for this run by role. Drafts survive a mode switch, but only roles of the current
  // preview with an agent receive theirs.
  const [notes, setNotes] = useState<Record<string, string>>({});
  const [openNotes, setOpenNotes] = useState<ReadonlySet<string>>(new Set());
  const [check, setCheck] = useState<Check>({ state: "checking" });
  const [attempt, setAttempt] = useState(0);
  const [failedLoad, setFailedLoad] = useState<string | null>(null);
  // The acknowledgement belongs to one preview. Any change of project, mode, revision or model clears it.
  const [acknowledged, setAcknowledged] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const generation = useRef(0);
  const live = useRef(true);
  // Set again on each mount: a remount in development must not leave every answer discarded.
  useEffect(() => {
    live.current = true;
    return () => { live.current = false; };
  }, []);
  const connected = useStore((s) => s.connection === "open");
  // The model each role had before any choice for this launch, to offer going back to it.
  const [base, setBase] = useState<Record<string, string>>({});
  // Signed in to another account, an agent may run with other models and access: the team is
  // checked again, and nothing confirmed for the previous account carries over.
  const agents = useStore((s) => s.agents);
  const key = JSON.stringify([previewKey(template, cwd, mode, models, agents), requested, valid]);
  useEffect(() => { if (cwd) onCwd?.(cwd); }, [cwd, onCwd]);
  useEffect(() => {
    if (!cwd) return;
    const mine = ++generation.current;
    setCheck({ state: "checking" });
    setAcknowledged(null);
    setExecution(null);
    if (!valid) return;
    const timer = setTimeout(() => void workflowActions.previewTeam({ templateId: template.id, templateUpdatedAt: template.updatedAt, cwd, mode, models, policy: requested }).then((result) => {
      // A late answer for an earlier team, project or mode must not replace the current one.
      if (!live.current || mine !== generation.current) return;
      if ("preview" in result) {
        const { mode: returned, members, policy } = result.preview;
        const wrongGraph = custom && (members.length !== template.steps.length ||
          members.some((m, i) => m.role !== "custom" || m.roleId !== template.steps[i]?.id));
        const wrongPolicy = requested && (!policy || policy.check !== requested.check ||
          JSON.stringify(policy.writers) !== JSON.stringify(requested.writers));
        if (returned !== mode || wrongGraph || wrongPolicy) {
          setCheck({ state: "failed", upgrade: true, error: "" });
          return;
        }
      }
      setCheck("preview" in result ? { state: "ready", key, preview: result.preview } : { state: "failed", ...result });
      if ("preview" in result) {
        setBase((current) => {
          const next = { ...current };
          for (const m of result.preview.members) {
            if (m.agentId && !Object.hasOwn(models, m.roleId)) next[m.roleId] = optionLabels({ ...template.team!.coordinator, options: m.options, agentId: m.agentId }).model;
          }
          return next;
        });
      }
    }), requested ? 220 : 0);
    return () => clearTimeout(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, attempt]);
  const preview = valid && check.state === "ready" && check.key === key ? check.preview : null;
  const confirm = preview?.members.filter((m) => m.needsConfirmation) ?? [];
  const confirmed = !confirm.length || acknowledged === preview?.token;
  const pending = preview?.members.filter(m => preview.effortPending?.includes(m.roleId) &&
    m.agentId && m.options.model && (m.role !== "synthesis" || !m.conditional)) ?? [];
  const needsEffort = pending.some(m => Object.keys(m.options).some(id =>
    /^(thought_level|thinking_level|thinking_effort|reasoning_effort|reasoningEffort|effort|thinking_budget)$/.test(id)));
  const prepare = async (member: WorkflowTeamMember) => {
    const model = member.options.model;
    if (!member.agentId || !model || busy) return;
    const mine = generation.current;
    setBusy(true);
    setAcknowledged(null);
    setExecution(null);
    try {
      const menu = await client().request("agents.options", { agentId: member.agentId, cwd, selected: { model }, prepare: true });
      if (!live.current || mine !== generation.current) return;
      if (menu.needsSession || !menu.options.some(o => o.category === "model" && o.currentValue === model)) {
        setFailedLoad(member.roleId);
      } else {
        setFailedLoad(null);
        setAttempt(n => n + 1);
      }
    } catch {
      if (live.current && mine === generation.current) setFailedLoad(member.roleId);
    } finally {
      if (live.current) setBusy(false);
    }
  };
  const ready = !!preview && !needsEffort && !!task.trim() && confirmed && (!execute || execution === preview.token) && !busy && connected &&
    (cwd === initialCwd || projects.some((p) => p.path === cwd));
  const groups = useMemo(() => {
    const members = preview?.members ?? [];
    if (preview?.mode === "custom") return [{ title: t("team.custom"), members }];
    return [
      { title: t("team.coordination"), members: members.filter((m) => m.role === "coordinator") },
      { title: t("team.specialists"), members: members.filter((m) => m.role === "specialist") },
      { title: t("team.delivery"), members: members.filter((m) => m.role !== "coordinator" && m.role !== "specialist") },
    ];
  }, [preview, t]);

  const start = async () => {
    if (!ready || !preview) return;
    setBusy(true);
    try {
      const supplements = Object.fromEntries(Object.entries(notes).filter(([id, text]) =>
        typeof text === "string" && text.trim() && preview.members.some((m) => m.roleId === id && m.agentId)));
      const run = await workflowActions.startTeam(template, cwd, {
        mode, task, models, supplements, policy: requested, preview: preview.token,
        ...(execute && { confirmExecution: execution === preview.token }),
        acknowledged: confirm.map((m) => m.roleId),
      });
      if (run && live.current) actions.navigate({ view: "workflow", runId: run.id, templateId: null });
      else if (live.current) setAttempt((n) => n + 1);
    } finally {
      if (live.current) setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogPopup className="team-start max-w-[40rem]">
        <div className="flex max-h-[88dvh] flex-col text-start text-sm">
        <div className="flex min-h-0 flex-col gap-4 overflow-auto p-5 pb-3">
          <div className="flex items-center gap-2 pe-8">
            <DialogTitle className="min-w-0 truncate">{template.name}</DialogTitle>
            <span className="team-tag"><LayersIcon className="size-3.5" />{t("team.starter")}</span>
            {!custom && last?.policy && <Button size="xs" variant="ghost-muted" disabled={busy} onClick={() => {
              const p = last.policy!;
              setMode(last.mode);
              setModels({});
              setRoute(p.route);
              setLimit(String(p.maxRevisions ?? defaultLimit));
              if (typeof p.review === "string") setKind(p.review);
              else if ("fixed" in p.review) { setKind("fixed"); setRounds(String(p.review.fixed)); }
              else { setKind("dimensions"); setTopics(p.review.dimensions.join("\n")); }
            }}>{t("team.repeatPolicy")}</Button>}
          </div>
          <Label className="flex flex-col gap-1.5">
            {t("team.task")}
            <Textarea autoFocus rows={3} className="min-h-20 resize-y font-normal" disabled={busy} value={task} placeholder={t("team.taskExample")} onChange={(e) => setTask(e.target.value)} />
          </Label>
          {draftText?.trim() && !task && <Button size="xs" variant="outline" className="self-start" disabled={busy} onClick={() => setTask(draftText)}>{t("team.copyDraft")}</Button>}
          {/* What each mode produces, in plain words. */}
          <div className="team-modes" role="radiogroup" aria-label={t("team.route")}>
            {launchModes(template).map((m) => {
              const Icon = m === "custom" ? GitBranchIcon : m === "analysis" ? SearchIcon : CircleCheckIcon;
              return (
                <button key={m} type="button" role="radio" aria-checked={mode === m} disabled={busy}
                  className={cn("team-mode-card", m === "implementation" && "team-mode-impl")}
                  onClick={() => { if (m !== mode) { setMode(m); setRoute("adaptive"); setModels({}); } }}>
                  <Icon className="size-4 shrink-0" />
                  <span className="min-w-0">
                    <span className="block font-semibold">{t(`team.${m}`)}</span>
                    <span className="block text-xs leading-snug text-muted-foreground">{t(m === "custom" ? "team.resultCustom" : m === "analysis" ? "team.resultAnalysis" : "team.resultImplementation")}</span>
                  </span>
                </button>
              );
            })}
          </div>
          {!custom && <fieldset className="team-policy" disabled={busy}>
            <label>{t("team.collab")}
              <select value={route} onChange={(e) => { setRoute(e.target.value as TeamRoute); setModels({}); }}>
                <option value="adaptive">{t("team.adaptive")}</option>
                <option value="delegate">{t("team.delegate")}</option>
                {implementation ? <option value="direct">{t("team.direct")}</option> : <>
                  <option value="consult">{t("team.consult")}</option>
                  <option value="parallel_review">{t("team.parallel_review")}</option>
                </>}
              </select>
            </label>
            {implementation && <>
              <label>{t("team.reviewPolicy")}
                <select value={kind} onChange={(e) => setKind(e.target.value as typeof kind)}>
                  {(["once", "until_pass", "fixed", "dimensions", "by_diff"] as const).map((k) => <option value={k} key={k}>{t(`team.${k}`)}</option>)}
                </select>
              </label>
              {kind === "fixed" && <label>{t("team.required")}<input type="number" min="1" max="100" value={rounds} onChange={(e) => setRounds(e.target.value)} /></label>}
              {kind !== "once" && <label>{t("team.revisions")}<input type="number" min="0" max="100" value={limit} onChange={(e) => setLimit(e.target.value)} /></label>}
              {kind === "dimensions" && <label className="col-span-full">{t("team.topics")}<Textarea rows={3} value={topics} onChange={(e) => setTopics(e.target.value)} /></label>}
              <details className="col-span-full min-w-0 text-xs">
                <summary className="cursor-pointer font-medium">{t(route === "direct" ? "team.parallelOptions" : "team.command")}</summary>
                <label className="mt-2">{t("team.command")}<input value={command} placeholder="cargo test --locked" onChange={e => setCommand(e.target.value)} /></label>
                {route === "direct" && <label className="mt-2">{t("team.briefs")}<Textarea rows={2} value={briefs} onChange={e => setBriefs(e.target.value)} /></label>}
              </details>
            </>}
            <p className="col-span-full text-xs text-muted-foreground">
              {t(route === "consult" ? "team.hintConsult" : route === "parallel_review" ? "team.hintParallel" :
                route === "delegate" ? "team.hintDelegate" : route === "direct" ? "team.hintDirect" : implementation ? "team.routeImplementation" : "team.routeAnalysis")}
              {implementation && (kind === "fixed" || kind === "dimensions" || kind === "by_diff") ? " " + t("team.resetReview") : null}
              {implementation && !policy.check && <span className="mt-1 block">{t("team.reportOnly")}</span>}
              {policy.writers && <span className="mt-1 block">{t("team.integrateHint")}</span>}
            </p>
          </fieldset>}
          <Label className="flex flex-col gap-1.5">
            {t("workflow.project")}
            <select className="h-9 w-full rounded-lg border bg-popover px-2 font-normal" value={cwd} disabled={busy} onChange={(e) => { setCwd(e.target.value); setModels({}); }}>
              {initialCwd && !projects.some((p) => p.path === initialCwd) && <option value={initialCwd}>{initialCwd}</option>}
              {!initialCwd && !projects.some((p) => p.path === cwd) && <option disabled value={cwd}>{projects.length ? t("workflow.project") : t("sidebar.noProjects")}</option>}
              {projects.map((p) => <option key={p.path} value={p.path}>{p.name}</option>)}
            </select>
            {cwd && <span dir="auto" title={cwd} className="truncate text-xs font-normal text-muted-foreground">{cwd}</span>}
          </Label>
          <section className="team-roster" aria-label={t("team.roster")}>
            <h3>{t("team.roster")}</h3>
            {pending.map(m => <div key={m.roleId} className="flex items-center gap-2 text-xs">
              <span>{m.title} · {t("workflow.effort")}</span>
              <Button size="xs" variant="outline" disabled={busy || !connected} title={t("composer.callLoadHint")}
                onClick={() => void prepare(m)}>{t(failedLoad === m.roleId ? "common.retry" : "composer.callLoad")}</Button>
            </div>)}
            {preview ? (() => {
              // Read only is promised only where every agent role is known to be read only.
              const agents = preview.members.filter((m) => m.agentId);
              const writers = agents.filter((m) => m.access === "writable");
              const unsure = agents.filter((m) => m.access !== "writable" && (m.access !== "read" || m.planNote));
              const parts = [
                writers.length ? t("team.writers", { names: writers.map((m) => m.title).join("、") }) : "",
                unsure.length ? t("team.mayWrite", { names: unsure.map((m) => m.title).join("、") }) : "",
              ].filter(Boolean);
              const text = parts.length ? parts.join(" ") : t("team.noWriters");
              const risk = parts.length > 0;
              return (
                <p className={cn("team-writers", risk && "team-writers-on")}>
                  {risk ? <TriangleAlertIcon className="size-4 shrink-0" /> : <CircleCheckIcon className="size-4 shrink-0" />}
                  {text}
                </p>
              );
            })() : null}
            {!valid ? <p className="text-sm text-destructive-foreground" role="alert">{kind === "dimensions" && !topics.trim() ? t("team.topics") : t("team.required")+" 1–100 · "+t("team.revisions")+" 0–100"}</p> : check.state === "checking" ? (
              <p className="flex items-center gap-2 py-3 text-muted-foreground"><Spinner className="size-4" />{t("team.checking")}</p>
            ) : check.state === "failed" ? (
              <div className="flex items-start gap-2 rounded-xl bg-destructive/8 p-3 text-destructive-foreground" role="alert">
                <CircleAlertIcon className="mt-0.5 size-4 shrink-0" />
                <span className="min-w-0 flex-1 break-words">{check.upgrade ? t("team.hostUpgrade") : t("team.checkFailed", { reason: check.error })}</span>
                {/* A model the host refused is undone here; the task and notes stay. */}
                {!check.upgrade && Object.keys(models).length ? (
                  <Button size="xs" variant="outline" onClick={() => setModels({})}>{t("team.undoModels")}</Button>
                ) : null}
                {!check.upgrade && <Button size="xs" variant="outline" onClick={() => setAttempt((n) => n + 1)}>{t("common.retry")}</Button>}
              </div>
            ) : groups.map((group) => group.members.length ? (
              <div key={group.title} className="team-roster-group">
                <h4>{group.title}</h4>
                {group.members.map((member) => (
                  <MemberRow key={member.roleId} member={member} template={template} model={ownValue(models, member.roleId)} cwd={cwd}
                    base={ownValue(base, member.roleId)} note={ownValue(notes, member.roleId) ?? ""} noteOpen={openNotes.has(member.roleId)}
                    toggleNote={() => setOpenNotes((current) => {
                      const next = new Set(current);
                      if (!next.delete(member.roleId)) next.add(member.roleId);
                      return next;
                    })}
                    writeNote={(text) => setNotes((current) => ({ ...current, [member.roleId]: text }))}
                    disabled={busy} choose={(model) => setModels((current) => {
                      const next = { ...current };
                      if (model) next[member.roleId] = model;
                      else delete next[member.roleId];
                      return next;
                    })} />
                ))}
              </div>
            ) : null)}
          </section>
          {preview && implementation ? (
            <p className="text-xs leading-relaxed text-muted-foreground">
              {kind === "once" ? t("team.oneHint") : t("team.limits", { auto: preview.sendBackLimit, manual: preview.acceptanceLimit })}
            </p>
          ) : null}
        </div>
        {/* The confirmation and Run stay in reach however long the roster is. */}
        <footer className="team-start-footer">
          {preview && execute && <label className="team-confirm">
            <input type="checkbox" className="size-4 shrink-0 accent-primary" checked={execution === preview.token} disabled={busy}
              onChange={e => setExecution(e.target.checked ? preview.token : null)} />
            <span className="max-h-20 min-w-0 overflow-auto break-all">{t(policy.writers ? policy.check ? "team.execute" : "team.createTrees" : "team.runCheck")} {policy.check}{policy.writers && <span className="block whitespace-pre-wrap">{policy.writers.join("\n")}</span>}</span>
          </label>}
          {preview && confirm.length ? (
            <label className="team-confirm">
              <input type="checkbox" className="mt-0.5 size-4 shrink-0 accent-primary" checked={acknowledged === preview.token} disabled={busy}
                onChange={(e) => setAcknowledged(e.target.checked ? preview.token : null)} />
              <span className="min-w-0">
                <span className="font-medium">{t("team.confirm", { n: confirm.length })}</span>
                <span className="mt-0.5 block text-xs text-muted-foreground">{confirm.map((m) => m.title).join("、")}</span>
                <span className="mt-1 block text-xs text-muted-foreground">{t("team.disclosure")}</span>
              </span>
            </label>
          ) : null}
          <div className="flex flex-wrap items-center justify-end gap-2">
            {!connected ? <span className="me-auto text-xs text-muted-foreground">{t("native.reconnecting")}</span> : null}
            <Button size="sm" variant="ghost" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
            <Button size="sm" disabled={!ready} onClick={() => void start()}>{busy ? <Spinner className="size-4" /> : <PlayIcon />}{t("workflow.run")}</Button>
          </div>
        </footer>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

function MemberRow({ member, template, model, cwd, base, note, noteOpen, toggleNote, writeNote, disabled, choose }: {
  member: WorkflowTeamMember;
  template: WorkflowTemplate;
  model?: string;
  cwd: string;
  /** The model before any choice for this launch. */
  base?: string;
  note: string;
  noteOpen: boolean;
  toggleNote: () => void;
  writeNote: (text: string) => void;
  disabled: boolean;
  choose: (model: string) => void;
}) {
  const t = useT();
  const human = !member.agentId;
  // The synthesis follows the coordinator's model; only roles with their own agent take a choice.
  const own = !human && (member.role !== "synthesis" || !member.conditional);
  // The menus of the project and account this preview names.
  const options = useAgentOptions(own ? member.agentId : null, cwd, member.account);
  const models = options.find((o) => o.category === "model");
  // Each access value by the name its agent gives it, where the menu says; else as it is.
  const access = Object.entries(member.options)
    .filter(([id]) => !/model|effort|thought/i.test(id))
    .map(([id, value]) => {
      const name = options.find((o) => o.id === id)?.choices.find((c) => c.value === value)?.name;
      // A cached menu can describe another Magpie build using the same mode ID.
      if (id === "mode" && value === "full-access" && member.agentId === "magpie") {
        if (member.magpieFullAccess == null) return t("team.access.unknown");
        return member.magpieFullAccess ? "Full Access" : "Workspace Access";
      }
      return name ?? value.replace(/^:/, "");
    });
  // With a choice made, the preview shows that one; going back restores the model from before.
  const saved = (model ? base : undefined) ?? optionLabels({ ...template.team!.coordinator, options: member.options, agentId: member.agentId }).model;
  return (
    <div className="team-member-wrap">
    <div className="team-member">
      <WorkflowMark agent={human ? null : member.agentId} />
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="truncate font-medium">{member.title}</span>
          {member.conditional ? <span className="team-if">{t(member.role === "synthesis" ? "team.ifAnySelected" : "team.ifSelected")}</span> : null}
        </div>
        <div className="truncate text-xs text-muted-foreground">
          {human ? t("team.you") : [member.agentId, member.account].filter(Boolean).join(" · ")}
        </div>
        {/* The values the role runs with, as the user confirms them: sandbox, approval, mode. */}
        {!human && access.length ? <div className="truncate text-[11.5px] text-muted-foreground" title={access.join(" · ")}>{access.join(" · ")}</div> : null}
        {member.planNote ? <div className="mt-0.5 flex items-center gap-1 text-[11px] text-warning-foreground"><TriangleAlertIcon className="size-3" />{t("team.planNote")}</div> : null}
      </div>
      {!human ? <span className={cn("team-access", ACCESS_TONE[member.access])}>{t(`team.access.${member.access}` as MessageKey)}</span> : null}
      {!human ? (
        <Button size="xs" variant="ghost-muted" disabled={disabled} aria-expanded={noteOpen}
          aria-label={`${t("team.optional")} · ${member.title}`}
          className={cn((note.trim() || model) && "text-primary")} onClick={toggleNote}>
          {t("team.optional")}<ChevronDownIcon className={cn("size-3.5 transition-transform", noteOpen && "rotate-180")} />
        </Button>
      ) : null}
    </div>
    {!human && noteOpen ? (
      // Optional for this run: another model the agent offers, and a note for this role only.
      <div className="team-optional">
        <label className="flex items-center gap-2 text-xs text-muted-foreground">
          {models?.name ?? t("team.savedModel")}
          {own && models ? (
            <select className="team-chip max-w-48" aria-label={`${models.name} · ${member.title}`} value={model ?? ""} disabled={disabled} onChange={(e) => choose(e.target.value)}>
              <option value="">{model ? t("team.restoreModel", { model: saved || t("team.savedModel") }) : saved || t("team.savedModel")}</option>
              {models.choices.map((c) => <option key={c.value} value={c.value}>{c.name}</option>)}
            </select>
          ) : <span className="text-foreground">{saved}</span>}
        </label>
        <Textarea rows={2} className="min-h-14 text-[13px]" disabled={disabled} value={note} placeholder={`${t("team.supplement")} · ${t("team.supplementHint")}`}
          aria-label={`${t("team.supplement")} · ${member.title}`} onChange={(e) => writeNote(e.target.value)} />
      </div>
    ) : null}
    </div>
  );
}
