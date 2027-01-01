import { useEffect, useMemo, useRef, useState } from "react";
import type { WorkflowDeliveryReport } from "~/api/bindings/WorkflowDeliveryReport";
import type { WorkflowRun } from "~/api/bindings/WorkflowRun";
import type { WorkflowSendBackNote } from "~/api/bindings/WorkflowSendBackNote";
import { CheckIcon, ChevronRightIcon, CircleAlertIcon, CircleCheckIcon, CircleDashedIcon, FileTextIcon, LayersIcon, SearchIcon, XIcon } from "~/components/icons";
import { Spinner } from "~/components/ui/primitives";
import type { MessageKey, Translate } from "~/i18n";
import { deliveryFor, discussionBudgets, discussionState, effectiveStep, isActive, isWaiting, reviewUsed, sendBackUsed, specialistRoster, TEAM, teamReports, teamStages, verificationState } from "./team";
import { Markdown, ReportLink } from "../chat/Markdown";
import { ThreadCwdContext } from "../chat/threadContext";
import { optionLabels, WorkflowMark } from "./WorkflowCanvas";
import { Button } from "~/components/ui/button";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";

/** The first thing a team run shows: where it is, who works, what waits for the user. */
export function TeamStatus({ run, onOpen, extra }: { run: WorkflowRun; onOpen: (stepId: string) => void; extra: (stepId: string) => React.ReactNode }) {
  const t = useT();
  const team = run.team!;
  const stages = teamStages(run, t);
  const live = stages.filter((s) => s.state !== "skipped");
  const current = live.findIndex((s) => s.state === "waiting" || s.state === "active");
  const at = current >= 0 ? current : run.status === "done" ? live.length - 1 : live.findIndex((s) => s.state === "pending");
  const def = (id: string) => run.template.steps.find((s) => s.id === id);
  const member = (id: string) => team.members.find((m) => m.roleId === id);
  const ended = run.status === "done" || run.status === "stopped";
  // A step that waits for an answer in its session needs the user, not patience.
  const working = ended ? [] : run.steps.filter((s) => isActive(s.status));
  // A stopped run can still show a session that did not stop.
  const waiting = run.status === "done" ? []
    : run.steps.filter((s) => run.attention.some((a) => a.stepId === s.stepId)
      || (!ended && (s.status === "awaiting_decision" || s.status === "awaiting_input")));
  // The run keeps every send-back with its reason and source, also after its step took it.
  const feedback = team.sendBackNotes.at(-1);
  const review = team.policy?.review;
  const required = typeof review === "object" ? ("fixed" in review ? review.fixed : review.dimensions.length) : review === "by_diff" ? team.evidence?.topics.length ?? "–" : 1;
  const model = (id: string) => {
    const d = def(id);
    return d ? optionLabels(effectiveStep(run, d)).model : "";
  };
  return (
    <section className="team-status" aria-label={run.template.name}>
      <header>
        <span className={cn("team-mode-pill", team.mode === "implementation" && "team-impl")}>
          {team.mode === "analysis" ? <SearchIcon className="size-3.5" /> : <CircleCheckIcon className="size-3.5" />}
          {t(team.mode === "analysis" ? "team.analysis" : "team.implementation")}
        </span>
        {at >= 0 ? <span className="text-xs text-muted-foreground">{t("team.stage", { n: at + 1, total: live.length })} · {live[at]!.label}</span> : null}
      </header>
      {run.task ? <p className="team-task" title={run.task}>{run.task}</p> : null}
      <ol className="team-track">
        {live.map((s, i) => (
          <li key={s.key} className={cn(`team-track-${s.state}`, i === at && "team-track-here")} title={s.label}>
            <span className="team-track-dot">{s.state === "done" ? <CheckIcon /> : null}</span>
            <span className="team-track-label">{s.label}</span>
          </li>
        ))}
      </ol>
      <TeamDiscussion run={run} onOpen={onOpen} />
      {waiting.length ? (
        <div className="team-block team-needs">
          <h3><CircleAlertIcon className="size-4" />{t("team.needsYou")}</h3>
          {waiting.map((s) => (
            <div key={s.stepId} className="team-need">
              <div className="font-medium">{def(s.stepId)?.title}</div>
              {extra(s.stepId)}
            </div>
          ))}
        </div>
      ) : null}
      {/* Who works now. While the run only waits for the user, the block above says enough. */}
      {working.length || (!waiting.length && run.status !== "done") ? <div className="team-block">
        <h3>{t("team.now")}</h3>
        {working.length ? working.map((s) => (
          <div key={s.stepId} className="team-now">
            <WorkflowMark agent={member(s.stepId)?.agentId ?? def(s.stepId)?.agentId ?? "bot"} />
            <div className="min-w-0 flex-1">
              <div className="truncate font-medium">{def(s.stepId)?.title}</div>
              <div className="truncate text-xs text-muted-foreground">{model(s.stepId)} · {t("workflow.round", { n: s.rounds })}</div>
            </div>
            <span className="team-now-status"><Spinner className="size-3.5" />{t(`workflow.status.${s.status}` as MessageKey)}</span>
            {s.threadId ? <Button size="xs" variant="outline" onClick={() => onOpen(s.stepId)}>{t("team.openSession")}</Button> : null}
          </div>
        )) : <p className="text-sm text-muted-foreground">{t("team.nothingRunning")}</p>}
      </div> : null}
      {run.status !== "done" && team.evidence && <Evidence run={run} />}
      {!ended && team.policy?.route === "delegate" && team.selection && team.selection.length < 12 &&
        working.some(s => team.selection!.includes(s.stepId)) && <AddTask key={run.id} run={run} />}
      {(team.policy || !!team.reviewRecords?.length) && team.mode === "implementation" && (
        <details className="team-checks">
          <summary>{t("team.checks")} · {t("team.required")} {team.passedReviews ?? 0}/{required}</summary>
          {team.reviewRecords?.map((r,i) => <div key={i} className="border-t py-2 whitespace-pre-wrap break-words">
            <strong>{t("workflow.round", { n: r.turn })} · {r.passIndex}/{required} · {t(r.verdict === "pass" ? "team.checkPass" : r.verdict === "manual" ? "team.manual" : r.verdict === "revise" ? "workflow.sendBack" : r.verdict === "blocked" ? "team.checkBlocked" : "team.checkInvalid")}</strong>
            {typeof review === "object" && "dimensions" in review && <p>{review.dimensions[r.passIndex - 1]}</p>}
            <p>{r.summary}</p>
          </div>)}
        </details>
      )}
      {feedback && feedback.fromStep !== TEAM.synthesis ? (
        <div className="team-block">
          <h3>{t("team.latestNotes")} · {noteSource(run, feedback, t)} → {def(feedback.toStep)?.title} · {t("workflow.round", { n: feedback.round })}</h3>
          <ul className="team-feedback">{feedback.comments.map((c, i) => <li key={i}>{c}</li>)}</ul>
        </div>
      ) : null}
    </section>
  );
}

export function TeamDiscussion({ run, onOpen }: { run: WorkflowRun; onOpen: (stepId: string) => void }) {
  const t = useT();
  const compare = useMemo(() => discussionState(run), [run]);
  const discussion = useMemo(() => compare || run.status === "done" ? null : discussionBudgets(run), [compare, run]);
  const implementation = run.team?.mode === "implementation";
  if (!discussion?.size && !implementation && !compare) return null;
  const limit = (id: string) => run.template.steps.find(s => s.id === id)?.sendBackLimit;
  const review = limit(TEAM.reviewer) ?? run.template.team?.reviewer.sendBackLimit;
  const manual = limit(TEAM.acceptance) ?? run.template.team?.acceptance.sendBackLimit;
  return <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs break-words text-muted-foreground tabular-nums">
    {compare && (compare.skipped ? <span>{t("team.noDiscussion")}</span> :
      <details key={compare.synthesis.rounds + "/" + compare.deciding} className="team-discussion"
        open={compare.deciding || compare.synthesis.status === "awaiting_fix"}>
        <summary className="cursor-pointer font-medium text-foreground">
          {t("team.compareEvidence")} · {t("workflow.round", {n: compare.synthesis.rounds})}
        </summary>
        {compare.synthesis.result && run.status !== "done" &&
          <p className="my-2 max-h-32 overflow-auto whitespace-pre-wrap text-foreground">{compare.synthesis.result}</p>}
        <div className="mt-2 grid gap-2 [grid-template-columns:repeat(auto-fit,minmax(min(100%,14rem),1fr))]">
          {compare.rows.map(({id, title, state, feedback, budget}) =>
            <article key={id} className={cn("min-w-0 space-y-2 rounded-xl border bg-background p-3", feedback && "border-warning/50")}>
              <h4 className="font-semibold text-foreground">{title}</h4>
              {budget && <span className="block">{t("team.automatic", {used:budget.used,limit:budget.limit})}</span>}
              {state && state.status !== "done" && <span className="block">{t(`workflow.status.${state.status}` as MessageKey)}</span>}
              {feedback?.comments.map((c,i) => <p key={i} className="whitespace-pre-wrap text-warning-foreground">{c}</p>)}
              {state?.result && <p className="max-h-36 overflow-auto whitespace-pre-wrap text-foreground">
                {state.status !== "done" && <span className="team-tag me-2">{t("team.staleReport")}</span>}
                {state.result}
              </p>}
              {state?.threadId && <Button size="xs" variant="outline" onClick={() => onOpen(id)}>{t("team.openSession")}</Button>}
            </article>)}
        </div>
      </details>)}
    {!!discussion?.size && <span className="basis-full">{t("team.exchange")} · {
      [...discussion.values()].map(b => `${b.title} ${b.used}/${b.limit}`).join(" · ")
    }</span>}
    {implementation && review != null && <span>{t("team.role.reviewer")} · {t("team.automatic", { used: reviewUsed(run), limit: review })}</span>}
    {implementation && manual != null && <span>{t("team.role.acceptance")} · {sendBackUsed(run, TEAM.acceptance)}/{manual}</span>}
  </div>;
}

/** Only the host sends full reports. A lost receipt triggers a status read, never another send. */
export function TeamDelivery({ run, onOpen }: { run: WorkflowRun; onOpen: (id: string) => void }) {
  const t = useT();
  const connected = useStore(s => s.connection === "open");
  const key = "workflows.sendResult:" + run.id;
  const sending = useWorkflows(s => s.sending.has(key));
  const [unknown, setUnknown] = useState(false);
  const team = run.team!;
  const reports = useMemo(() => teamReports(run), [run]);
  const [attempt, retry] = useState(0);
  const [archive, setArchive] = useState<{ runId: string; version: number; attempt: number; rows: WorkflowDeliveryReport[] | null }>();
  const current = archive?.runId === run.id && archive.version === run.updatedAt && archive.attempt === attempt;
  const full = current ? archive.rows : null;
  const files = useMemo(() => {
    const unique = new Map<string, { cwd: string; href: string }>();
    full?.forEach((row, index) => {
      const cwd = reports[index]?.state.cwd ?? run.cwd;
      for (const href of row.links) {
        const link = /^https?:\/\//i.test(href) ? href : JSON.stringify([cwd, href]);
        unique.set(link, { cwd, href });
      }
    });
    return [...unique];
  }, [full, reports, run.cwd]);
  useEffect(() => {
    // Only the completed run page requests a delivery. The list and chat cards use the snapshot.
    if (!connected || run.status !== "done" || !run.team || current) return;
    let active = true;
    void workflowActions.delivery(run.id, run.updatedAt).then(result => {
      if (active) setArchive({ runId: run.id, version: run.updatedAt, attempt, rows: deliveryFor(run, result) });
    });
    return () => { active = false; };
  }, [run, attempt, connected, current]);
  const refresh = async () => {
    const next = await workflowActions.get(run.id);
    setUnknown(!next);
  };
  const send = () => workflowActions.whileSending(key, async () => {
    const latest = useWorkflows.getState().runs[run.id];
    if (latest?.updatedAt !== run.updatedAt || latest.team?.resultSent != null) return;
    if (!await workflowActions.sendResult(run.id)) await refresh();
  });
  const verify = verificationState(run);
  const unavailable = !full && (current || !connected);
  const pending = team.resultSent == null && !unknown;
  const primaryCount = reports.filter(r => r.delivery).length;
  const primary = reports.map(({step, state, delivery, truncated}, i) => {
    const row = full?.[i];
    return <ReportRow key={step.id} title={row?.title ?? step.title}
      body={row?.body ?? state.result ?? ""} complete={!!row} cwd={state.cwd ?? run.cwd}
      primary={delivery} clipped={row?.truncated ?? truncated}
      onOpen={state.threadId ? () => onOpen(step.id) : undefined} />;
  });
  return <section className="team-status">
    <header>
      <FileTextIcon className="size-4" />
      <h3 className="flex-1 text-sm font-semibold">{t("team.delivery")}</h3>
      <span className={cn("team-tag", verify === "passed" && "text-success", verify === "failed" && "text-destructive-foreground")}>
        {t(verify === "passed" ? "team.hostPassed" : verify === "failed" ? "team.hostFailed" : "team.hostNotRun")}
      </span>
      {team.originThreadId && <span className="text-xs text-muted-foreground">
        {t(team.resultSent ? "team.sent" : pending ? "team.notSent" : "team.checkOrigin")}
      </span>}
    </header>
    {unavailable ? <div className="flex flex-wrap items-center justify-between gap-1 text-xs text-warning-foreground" role="status">
      {t("team.reportUnavailable")}
      <Button size="xs" variant="outline" disabled={!connected} onClick={() => retry(n => n + 1)}>{t("common.retry")}</Button>
    </div> : !current && <p className="flex items-center gap-2 text-xs text-muted-foreground" role="status">
      <Spinner className="size-3" />{t("common.loading")}
    </p>}
    {!reports.length && <p className="text-xs text-muted-foreground">{t("team.noReport")}</p>}
    <div className="grid min-w-0 gap-2">{primary.slice(0, primaryCount)}</div>
    {files.length > 0 && <div>
      <h4 className="mb-1 text-xs font-medium">{t("files.title")} · {files.length}</h4>
      <ul className="max-h-32 space-y-1 overflow-auto">
        {files.map(([id, {href, cwd}]) => <li key={id} className="flex items-center gap-1 text-xs break-all text-primary">
          <FileTextIcon className="size-3.5 shrink-0" />
          <ThreadCwdContext value={cwd}><ReportLink href={href} /></ThreadCwdContext>
        </li>)}
      </ul>
    </div>}
    {primaryCount < reports.length && <details open={!primaryCount}>
      <summary className="cursor-pointer text-xs text-muted-foreground">{t("sidebar.showMore", {n:reports.length-primaryCount})}</summary>
      <div className="mt-2 grid min-w-0 gap-2">{primary.slice(primaryCount)}</div>
    </details>}
    {team.originThreadId && <footer className="flex flex-wrap items-center justify-between gap-2 border-t pt-3">
      <p className="min-w-0 flex-1 basis-56 text-xs text-muted-foreground">{t("team.deliveryHint")}</p>
      {pending && reports.length > 0 && <Button size="sm" disabled={!connected || sending} onClick={() => void send()}>
        {sending && <Spinner className="size-3" />}{t("team.sendResult")}
      </Button>}
      {!pending && !team.resultSent && <Button size="xs" variant="outline" disabled={!connected || sending}
        onClick={() => void workflowActions.whileSending(key, refresh)}>{t("raw.refresh")}</Button>}
    </footer>}
  </section>;
}

/** Render long Markdown only when requested. Links include paths beyond the 4 KiB display preview. */
function ReportRow({ title, body, primary, clipped, cwd, complete, onOpen }: {
  title: string; body: string; primary: boolean; clipped: boolean; cwd: string; complete: boolean; onOpen?: () => void;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return <ThreadCwdContext value={cwd}>
    <article className={cn("min-w-0 rounded-xl border p-2.5", primary && "bg-muted/40")}>
      <div className="flex flex-wrap items-center gap-2">
        {primary && <span className="team-tag">{t("team.result")}</span>}
        <button type="button" aria-expanded={open} className="flex min-w-0 flex-1 cursor-pointer items-center gap-1 text-start text-[13px] font-medium"
          onClick={() => setOpen(!open)}>
          <ChevronRightIcon className={cn("size-4 shrink-0", open && "rotate-90")} />
          <span className="truncate" title={title}>{title}</span>
        </button>
        {onOpen && <Button size="xs" variant="ghost-muted" aria-label={t("team.openSession") + " · " + title}
          onClick={onOpen}>{t("team.openSession")}</Button>}
      </div>
      {open ? <div className="mt-2 max-h-[42dvh] overflow-auto px-1 text-[13px]"><Markdown text={body} /></div> :
        primary && <p className="mt-1 line-clamp-3 whitespace-pre-wrap text-[13px] break-words">{body.slice(0, 600)}</p>}
      {clipped && <p className="mt-1 text-xs text-warning-foreground">{t(complete ? "team.reportClipped" : "team.truncated")}</p>}
    </article>
  </ThreadCwdContext>;
}

function Evidence({ run }: { run: WorkflowRun }) {
  const t = useT();
  const evidence = run.team?.evidence;
  return <div className="team-block text-xs break-all">
    {evidence?.fingerprint && <strong>{t("team.snapshot")} {evidence.fingerprint.slice(0, 12)} · {evidence.topics.join(", ")}</strong>}
    {evidence?.failure ? <p className="text-destructive">{evidence.failure}</p> :
      evidence?.exitCode != null ? <p className={evidence.exitCode === 0 ? "text-success" : "text-destructive"}>{run.team?.policy?.check} · exit {evidence.exitCode} · {evidence.elapsedMs} ms</p> :
        <p className="team-unverified">{t("team.reportOnly")}</p>}
  </div>;
}

function AddTask({ run }: { run: WorkflowRun }) {
  const t = useT();
  const connected = useStore(s => s.connection === "open");
  const [task, write] = useState("");
  const [role, choose] = useState("");
  const [busy, setBusy] = useState(false);
  const team = run.team!;
  const roles = team.members.filter(m => m.role === "specialist" && !team.selection?.includes(m.roleId));
  if (!roles.length) return null;
  return <form className="flex flex-wrap items-center gap-2 border-t pt-3 text-sm" onSubmit={async e => {
    e.preventDefault();
    if (busy || !connected || !task.trim()) return;
    setBusy(true);
    try {
      const join = run.template.steps.some(s => s.id === TEAM.synthesis) ? TEAM.synthesis : TEAM.author;
      if (await workflowActions.decide(run, join,
        { add_task: { role: role || roles[0]!.roleId, task } })) write("");
    } finally { setBusy(false); }
  }}>
    <select className="h-8 max-w-full rounded-lg border bg-background px-2" aria-label={t("team.specialists")} disabled={busy} value={role || roles[0]!.roleId} onChange={e => choose(e.target.value)}>
      {roles.map(m => <option key={m.roleId} value={m.roleId}>{m.title}</option>)}
    </select>
    <input className="h-8 min-w-28 flex-1 rounded-lg border bg-background px-2" aria-label={t("team.addTask")} placeholder={t("team.task")} value={task} disabled={busy} onChange={e => write(e.target.value)} />
    <Button type="submit" size="sm" disabled={busy || !connected || !task.trim() || new TextEncoder().encode(task).length > 2048}>{t("team.addTask")}</Button>
  </form>;
}

/** Every role in route order with its real state, round and first line. */
export function TeamProcess({ run, onOpen }: { run: WorkflowRun; onOpen: (stepId: string) => void }) {
  const t = useT();
  const team = run.team!;
  const saved = run.template.team;
  const skipped = saved && team.selection && team.policy?.route !== "delegate" && team.policy?.route !== "direct"
    ? specialistRoster(saved, team.mode).filter(s => !team.selection!.includes(s.id)) : [];
  const { slowest, states } = useMemo(() => {
    const states = new Map<string, WorkflowRun["steps"][number]>();
    let slowest: WorkflowRun["steps"][number] | undefined;
    for (const state of run.steps) {
      states.set(state.stepId, state);
      if (state.metrics && (!slowest || state.metrics.elapsedMs > slowest.metrics!.elapsedMs)) slowest = state;
    }
    return {slowest, states};
  }, [run.steps]);
  const steps = run.template.steps;
  return (
    <section className="team-process" aria-label={t("team.process")}>
      <h3>{t("team.process")}</h3>
      {slowest && <p className="text-xs text-muted-foreground">{t("team.slowest")} · {steps.find(s => s.id === slowest.stepId)?.title} · {slowest.metrics!.elapsedMs} ms</p>}
      <ol>
        {steps.map((step) => {
          const state = states.get(step.id);
          const status = state?.status ?? "pending";
          // Only a finished round has a line to show: a step that runs again, or waits to, would
          // otherwise show its earlier round as if it were current.
          const first = status === "done" ? readable(state?.result ?? null, step.id)?.text?.split("\n").find((line) => line.trim()) : undefined;
          return (
            <li key={step.id} className={cn("team-process-row", `team-p-${status}`)}>
              <span className="team-process-icon">
                {status === "done" ? <CheckIcon className="size-3.5" /> : isActive(status) ? <Spinner className="size-3.5" />
                  : isWaiting(status) ? <CircleAlertIcon className="size-3.5" /> : <CircleDashedIcon className="size-3.5" />}
              </span>
              <div className="min-w-0 flex-1">
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate font-medium" title={step.title}>{step.title}</span>
                  {state && state.rounds > 1 ? <span className="shrink-0 text-xs text-muted-foreground">{t("workflow.round", { n: state.rounds })}</span> : null}
                  <span className="ms-auto shrink-0 text-xs text-muted-foreground">{t(`workflow.status.${status}` as MessageKey)}</span>
                </div>
                {first ? <p className="truncate text-xs text-muted-foreground" title={first}>{first}</p> : null}
                {state?.metrics && <p className="text-xs text-muted-foreground">{state.metrics.elapsedMs} ms
                  {state.metrics.input != null && ` · ↓ ${state.metrics.input} tokens`}{state.metrics.output != null && ` · ↑ ${state.metrics.output} tokens`}</p>}
                {state?.cwd && <p className="text-xs break-all">{state.cwd}</p>}
              </div>
              {state?.threadId ? <Button size="icon-xs" variant="ghost-muted" aria-label={`${t("team.openSession")} · ${step.title}`} title={t("team.openSession")} onClick={() => onOpen(step.id)}><ChevronRightIcon /></Button> : null}
            </li>
          );
        })}
      </ol>
      {skipped.length ? <p className="team-skipped-line">{t("team.notSelectedCount", { names: skipped.map((s) => s.title).join("、") })}</p> : null}
    </section>
  );
}

/** Who sent work back: the step, and whether the user decided it there. */
export function noteSource(run: WorkflowRun, note: WorkflowSendBackNote, t: Translate) {
  const from = run.template.steps.find((s) => s.id === note.fromStep)?.title ?? note.fromStep;
  return note.manual && note.fromStep !== TEAM.acceptance ? `${from} · ${t("team.manual")}` : from;
}

/**
 * The review's final verdict is for Arco: hidden only when it is the last thing in the review, on
 * fence lines of its own, and holds an object with `pass`. Its conclusion is shown instead. Any
 * other report, or a review whose verdict Arco could not read, is shown whole.
 */
export function readable(result: string | null, stepId: string): { text: string | null; pass?: boolean } | null {
  if (!result) return null;
  const verdict = stepId === TEAM.reviewer ? finalVerdict(result) : null;
  if (!verdict) return { text: result };
  return { text: result.slice(0, verdict.start).trim() || null, pass: verdict.pass };
}

function finalVerdict(result: string): { start: number; pass: boolean } | null {
  const lines = result.split("\n");
  const fence = (line: string, open: boolean) => (open ? /^ {0,3}```arco-review[ \t]*\r?$/ : /^ {0,3}```[ \t]*\r?$/).test(line);
  const open = lines.findLastIndex((line) => fence(line, true));
  if (open < 0) return null;
  const close = lines.findIndex((line, i) => i > open && fence(line, false));
  if (close < 0 || lines.slice(close + 1).join("").trim()) return null;
  const body = lines.slice(open + 1, close).join("\n").trim();
  if (!body.startsWith("{")) return null;
  try {
    const value = JSON.parse(body) as { pass?: unknown };
    if (typeof value.pass !== "boolean") return null;
    return { start: lines.slice(0, open).join("\n").length, pass: value.pass };
  } catch {
    return null;
  }
}

/** Reports longer than this start folded. */
const LONG_REPORT = 900;

/**
 * The acceptance: what to check, the three reports and Approve or Send back. Approval never
 * commits. Below its container width the panel covers the run: it then takes the focus, keeps it
 * from the covered controls and closes with Escape.
 */
export function TeamAcceptance({ run, onClose }: { run: WorkflowRun; onClose: () => void }) {
  const t = useT();
  const connected = useStore((s) => s.connection === "open");
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const ref = useRef<HTMLElement>(null);
  const close = useRef(onClose);
  close.current = onClose;
  const state = run.steps.find((s) => s.stepId === TEAM.acceptance);
  const def = run.template.steps.find((s) => s.id === TEAM.acceptance);
  const deciding = state?.status === "awaiting_decision" && (run.status === "needs_attention" || run.status === "running");
  const reports = [TEAM.author, TEAM.verifier, TEAM.reviewer].map((id) => {
    const status = run.steps.find((s) => s.stepId === id)?.status;
    return {
      step: run.template.steps.find((s) => s.id === id),
      report: readable(run.steps.find((s) => s.stepId === id)?.result ?? null, id),
      truncated: run.team?.truncated.includes(id) ?? false,
      // After a send-back the earlier round's report stays until the step reports again.
      stale: status !== "done",
    };
  });
  const limit = def?.sendBackLimit ?? 0;
  const used = state?.sendBackUsed ?? 0;
  const canSendBack = !!def?.sendBack.length && used < limit;
  const checked = !!run.team?.policy?.check;
  const decide = async (decision: "approve" | "accept_report" | "send_back") => {
    setBusy(true);
    const done = await workflowActions.decide(run, TEAM.acceptance, decision, decision === "send_back" ? note.trim() : undefined);
    setBusy(false);
    if (done && decision === "send_back") setNote("");
  };
  useEffect(() => {
    const panel = ref.current;
    const covered = panel?.previousElementSibling as HTMLElement | null | undefined;
    if (!panel || !covered) return;
    const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    let overlay = false;
    const check = () => {
      const now = getComputedStyle(panel).position === "absolute";
      if (now === overlay) return;
      overlay = now;
      covered.inert = now;
      if (now && !panel.contains(document.activeElement)) panel.querySelector<HTMLElement>("h2")?.focus();
    };
    const observer = new ResizeObserver(check);
    observer.observe(panel.parentElement ?? panel);
    check();
    const onKey = (event: KeyboardEvent) => {
      if (overlay && event.key === "Escape" && !event.defaultPrevented) {
        event.preventDefault();
        close.current();
      }
    };
    document.addEventListener("keydown", onKey);
    return () => {
      observer.disconnect();
      document.removeEventListener("keydown", onKey);
      covered.inert = false;
      if (overlay && opener?.isConnected) opener.focus();
    };
  }, []);
  return (
    <aside ref={ref} className="team-accept" aria-label={def?.title}>
      <header>
        <WorkflowMark agent={null} />
        <div className="min-w-0 flex-1">
          <h2 className="truncate outline-none" tabIndex={-1}>{def?.title}</h2>
          <p>{t("team.reports")}</p>
        </div>
        <Button size="icon-xs" variant="ghost-muted" aria-label={t("common.close")} onClick={onClose}><XIcon /></Button>
      </header>
      <div className="team-reports">
        <Evidence run={run} />
        {def?.prompt.trim() ? (
          <div className="team-criteria">
            <h4>{t("team.criteria")}</h4>
            <p>{def.prompt}</p>
          </div>
        ) : null}
        {reports.map(({ step, report, truncated, stale }) => step ? (
          // Short reports start open; a long one starts folded and scrolls inside its card.
          <details key={step.id} open={!stale && (report?.text?.length ?? 0) <= LONG_REPORT}>
            <summary>
              <ChevronRightIcon className="team-chevron size-3.5 shrink-0 text-muted-foreground" />
              <WorkflowMark agent={step.agentId} />
              <span className="min-w-0 flex-1 truncate font-medium">{step.title}</span>
              {stale && report ? <span className="team-tag">{t("team.staleReport")}</span> : null}
              {report?.pass !== undefined ? (
                <span className={cn("team-tag", report.pass ? "team-tag-pass" : "team-tag-fail")}>{t(report.pass ? "team.verdictPass" : "team.verdictFail")}</span>
              ) : null}
            </summary>
            {truncated ? <p className="team-unverified">{t("team.truncated")}</p> : null}
            <p className={cn(!report?.text && "text-muted-foreground")}>{report?.text ?? (report ? t(report.pass ? "team.verdictPass" : "team.verdictFail") : t("team.noReport"))}</p>
          </details>
        ) : null)}
      </div>
      {deciding ? (
        <footer>
          {canSendBack ? (
            <input className="h-8 w-full rounded-lg border bg-background px-2.5 text-sm" aria-label={t("team.sendBackReason")} placeholder={t("team.sendBackReason")}
              value={note} onChange={(e) => setNote(e.target.value)} />
          ) : null}
          <ul className="team-means">
            <li><CircleCheckIcon className="size-3.5 shrink-0 text-success" />{t("team.approveMeans")}</li>
            {canSendBack ? <li><LayersIcon className="size-3.5 shrink-0 text-destructive" />{t("team.sendBackMeans", { left: limit - used })}</li>
              : def?.sendBack.length ? <li><CircleAlertIcon className="size-3.5 shrink-0 text-warning" />{t("team.noSendBacksLeft", { used, limit })}</li> : null}
          </ul>
          <div className="flex flex-wrap items-center justify-end gap-2">
            {!connected ? <span className="me-auto text-xs text-muted-foreground">{t("native.reconnecting")}</span> : null}
            {canSendBack ? (
              <Button size="sm" variant="outline" disabled={busy || !connected || !note.trim()} title={note.trim() ? undefined : t("team.sendBackReason")}
                onClick={() => void decide("send_back")}>{t("workflow.sendBack")}</Button>
            ) : null}
            <Button size="sm" disabled={busy || !connected} onClick={() => void decide(checked ? "approve" : "accept_report")}>{t(checked ? "workflow.approve" : "team.acceptReport")}</Button>
          </div>
        </footer>
      ) : null}
    </aside>
  );
}

/**
 * Every send-back with what was asked, by whom, in which round, and the sessions that hold the
 * rest. The run keeps these reasons after their step has taken them.
 */
export function TeamHistory({ run, onOpen }: { run: WorkflowRun; onOpen: (stepId: string) => void }) {
  const t = useT();
  const notes = run.team?.sendBackNotes ?? [];
  if (!notes.length) return null;
  const title = (id: string) => run.template.steps.find((s) => s.id === id)?.title ?? id;
  const linked = (id: string) => !!run.steps.find((s) => s.stepId === id)?.threadId;
  return (
    <section className="team-history" aria-label={t("team.history")}>
      <h3>{t("team.history")}</h3>
      {notes.map((note, i) => (
        <div key={i} className="team-history-item">
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 truncate text-[13px] font-semibold">{noteSource(run, note, t)} → {title(note.toStep)}</span>
            <span className="text-xs text-muted-foreground">{t("workflow.round", { n: note.round })}</span>
          </div>
          {note.comments.length ? <ul>{note.comments.map((c, j) => <li key={j}>{c}</li>)}</ul> : null}
          <div className="flex flex-wrap gap-1.5">
            {[note.fromStep, note.toStep].filter(linked).map((id) => (
              <Button key={id} size="xs" variant="outline" onClick={() => onOpen(id)}>{t("team.openSession")} · {title(id)}</Button>
            ))}
          </div>
        </div>
      ))}
    </section>
  );
}

/**
 * Continue for a step whose last message may have arrived: only after checking its history. A
 * step without a linked session is checked in the agent's own history, which the hint names.
 */
export function UnknownDelivery({ run, stepId, onOpen, checking = false }: { run: WorkflowRun; stepId: string; onOpen: (stepId: string) => void; checking?: boolean }) {
  const t = useT();
  const connected = useStore((s) => s.connection === "open");
  const state = run.steps.find((s) => s.stepId === stepId);
  const agent = run.team?.members.find((m) => m.roleId === stepId)?.agentId ?? run.template.steps.find((s) => s.id === stepId)?.agentId ?? "";
  return (
    <div className="flex flex-col gap-1.5">
      <p className="text-[11px] leading-snug text-muted-foreground">
        {checking ? t("team.notDeliveredHere") : state?.threadId ? t("team.notDeliveredHint") : t("team.notDeliveredUnlinked", { agent, cwd: run.cwd })}
      </p>
      <div className="flex flex-wrap gap-1.5">
        {state?.threadId && !checking ? <Button size="xs" variant="outline" onClick={() => onOpen(stepId)}>{t("team.checkHistory")}</Button> : null}
        <Button size="xs" variant="outline" disabled={!connected} onClick={() => void workflowActions.resumeNotDelivered(run, stepId)}>{t("team.notDelivered")}</Button>
        <Button size="xs" variant="ghost-muted" disabled={!connected} onClick={() => void workflowActions.stop(run.id)}>{t("workflow.stopRun")}</Button>
      </div>
    </div>
  );
}
