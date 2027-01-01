import { useEffect, useMemo, useRef, useState } from "react";
import type { ConfigOption } from "~/api/bindings/ConfigOption";
import type { WorkflowStep } from "~/api/bindings/WorkflowStep";
import type { WorkflowTeam } from "~/api/bindings/WorkflowTeam";
import type { WorkflowTeamMode } from "~/api/bindings/WorkflowTeamMode";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { ArcoMark } from "~/components/ArcoMark";
import { isAccessOption, localizeOption } from "~/components/chat/composerOptions";
import { ArrowLeftIcon, ChevronDownIcon, CircleCheckIcon, LayersIcon, PlayIcon, PlusIcon, SearchIcon, XIcon } from "~/components/icons";
import { Button } from "~/components/ui/button";
import { Segmented } from "~/components/ui/segmented";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { actions, useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { useAgentOptions } from "./agentOptions";
import { MAX_SEND_BACK_LIMIT } from "~/api/protocol";
import { accountKey, adoptedTeams, MAX_SPECIALISTS, newSpecialist, parseTeam, shareTeam, specialistKey, specialistRoster, specialistSources } from "./team";
import { TeamRoute } from "./TeamRoute";
import { TeamStartPanel } from "./TeamStart";
import { WorkflowMark } from "./WorkflowCanvas";

type Slot = "coordinator" | "synthesis" | "author" | "verifier" | "reviewer" | "acceptance";

export function TeamEditor({ initial }: { initial: WorkflowTemplate }) {
  const t = useT();
  const agents = useStore((s) => s.agents).filter((a) => a.installed);
  const [template, setTemplate] = useState(initial);
  const [mode, setMode] = useState<WorkflowTeamMode>("analysis");
  const [selected, setSelected] = useState<string | null>(null);
  const [starting, setStarting] = useState<WorkflowTemplate | null>(null);
  const [saving, setSaving] = useState(false);
  const [shared, setShared] = useState<string | null>(null);
  const [invalid, setInvalid] = useState(false);
  // A team has no project of its own. Its menus are read for the project the user chose when
  // launching it here, and else for none: each launch confirms them for its own project.
  const [launchCwd, setLaunchCwd] = useState<string | null>(null);
  const team = template.team!;
  const templates = useWorkflows(s => s.templates);
  const sources = useMemo(() => specialistSources(templates, template.id), [templates, template.id]);
  const linked = new Set(Object.values(team.specialistLinks ?? {}));
  const available = [...sources].filter(([key]) => !linked.has(key));
  const active = specialistRoster(team, mode);
  const inactive = team.specialists.filter(s => !active.includes(s));
  const pinned = active.some(s => team.requiredSpecialists?.includes(s.id));
  const current = useRef(template);
  useEffect(() => { current.current = template; }, [template]);
  const setTeam = (change: (team: WorkflowTeam) => WorkflowTeam) =>
    setTemplate((tpl) => ({ ...tpl, team: change(tpl.team!) }));
  const addSpecialist = (key?: string) => {
    const added = newSpecialist(t, team.coordinator.agentId ?? agents[0]?.id ?? null, team.specialists.length + 1);
    const alias = key && sources.get(key)?.alias;
    const category = key && sources.get(key)?.category;
    const source = key && sources.get(key)?.step;
    if (source) Object.assign(added, { title: source.title, prompt: source.prompt, agentId: source.agentId, options: { ...source.options } });
    setTeam(tm => ({ ...tm, specialists: [...tm.specialists, added],
      ...(alias && {specialistAliases:{...tm.specialistAliases,[added.id]:alias}}),
      ...(category && {specialistTypes:{...tm.specialistTypes,[added.id]:category}}),
      specialistModes: { ...tm.specialistModes, [added.id]: mode },
      ...(key && { specialistLinks: { ...tm.specialistLinks, [added.id]: key } }) }));
    setSelected(added.id);
  };
  const unlink = (id: string, remove: boolean) => setTeam(tm => {
    const specialistLinks = { ...tm.specialistLinks };
    const specialistModes = { ...tm.specialistModes };
    delete specialistLinks[id];
    const specialistTypes = {...tm.specialistTypes};
    const specialistAliases = {...tm.specialistAliases};
    if (remove) { delete specialistModes[id]; delete specialistTypes[id]; delete specialistAliases[id]; }
    return { ...tm, specialistLinks, specialistModes, specialistTypes, specialistAliases,
      requiredSpecialists: remove ? tm.requiredSpecialists?.filter(k=>k!==id) : tm.requiredSpecialists,
      specialists: remove ? tm.specialists.filter(s => s.id !== id) : tm.specialists };
  });
  const patchSlot = (slot: Slot, fields: Partial<WorkflowStep>) =>
    setTeam((tm) => ({ ...tm, [slot]: { ...tm[slot], ...fields } }));
  const patchSpecialist = (id: string, fields: Partial<WorkflowStep>) =>
    setTeam((tm) => ({ ...tm, specialists: tm.specialists.map((s) => (s.id === id ? { ...s, ...fields } : s)) }));
  // What the host holds. Edits made while a save is on its way stay unsaved.
  const [baseline, setBaseline] = useState(initial);
  const dirty = template.updatedAt === 0 || stable(template) !== stable(baseline);
  const fresh = useRef(initial.updatedAt === 0);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      adoptedTeams.delete(current.current.id);
    };
  }, []);

  const save = async () => {
    if (saving) return null;
    setSaving(true);
    const sent = template;
    try {
      const saved = await workflowActions.saveTemplate(sent);
      if (!saved) return null;
      const unchanged = current.current === sent;
      setBaseline(saved);
      setTemplate(draft => {
        if(draft.id !== saved.id) return draft;
        if(unchanged) return saved;
        let team = draft.team;
        if(team?.specialistLinks && saved.team?.specialistLinks) {
          const links = {...team.specialistLinks};
          for(const [id,value] of Object.entries(links)) {
            const next=saved.team.specialistLinks[id];
            if(value===sent.team?.specialistLinks?.[id] && next) links[id]=next;
          }
          team={...team,specialistLinks:links};
        }
        return {...draft,team,updatedAt:saved.updatedAt};
      });
      if (fresh.current) {
        fresh.current = false;
        // Only the editor still open on this draft follows it, and stays mounted on its new route.
        if (alive.current) {
          adoptedTeams.add(saved.id);
          actions.navigate({ view: "workflow", runId: null, templateId: saved.id }, true);
        }
      }
      return unchanged ? saved : null;
    } finally {
      setSaving(false);
    }
  };
  // A launch is bound to the saved revision, so unsaved edits are saved first.
  const run = async () => {
    const saved = dirty ? await save() : template;
    if (saved) setStarting(saved);
  };

  const select = (id: string) => {
    setSelected(id);
    document.getElementById(`team-role-${id}`)?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  };
  const roleCard = (slot: Slot | null, step: WorkflowStep, extra?: { remove?: () => void; inherits?: boolean }) => (
    <RoleCard key={step.id} step={step} agents={agents} cwd={launchCwd} selected={selected === step.id} inherits={extra?.inherits}
      reader={slot !== "author" && slot !== "verifier"} limit={slot === "reviewer" || slot === "acceptance" || (slot === null && active.includes(step) && !!team.consensus)}
      onFocus={() => setSelected(step.id)}
      patch={(fields) => (slot ? patchSlot(slot, fields) : patchSpecialist(step.id, fields))}
      remove={extra?.remove} />
  );

  return (
    <div className="wf-board flex-col">
      <div className="wf-toolbar">
        <Button variant="ghost-muted" size="icon-xs" aria-label={t("workflow.templates")} onClick={() => actions.navigate({ view: "workflow", templateId: null, runId: null })}><ArrowLeftIcon /></Button>
        <ArcoMark className="size-6" />
        <input value={template.name} onChange={(e) => setTemplate({ ...template, name: e.target.value })} className="h-7 min-w-16 flex-1 truncate px-1 font-semibold" aria-label={t("workflow.name")} />
        <span className="team-tag max-sm:hidden"><LayersIcon className="size-3.5" />{t("team.entry")}</span>
        <i />
        <Button size="xs" className="wf-save" variant="ghost" disabled={saving} onClick={() => void save()}>{t("common.save")}</Button>
        <Button size="xs" className="wf-play" disabled={saving} onClick={() => void run()}><PlayIcon />{t("workflow.run")}</Button>
      </div>
      {starting ? <TeamStartPanel template={starting} initialMode={mode} initialCwd={launchCwd} onCwd={setLaunchCwd} onClose={() => setStarting(null)} /> : null}
      <div className="team-layout">
        <section className="team-route" aria-label={t("team.route")}>
          <header>
            <div className="team-route-title">
              <h2>{t("team.route")}</h2>
              <p>{t(mode === "custom" ? "team.resultCustom" : mode === "implementation" ? "team.routeImplementation" : pinned ? "team.routePinned" : "team.routeAnalysis")}</p>
            </div>
            <Segmented label={t("team.route")} value={mode} onChange={setMode} className="shrink-0"
              options={[
                { value: "analysis", label: t("team.analysis"), icon: SearchIcon },
                { value: "implementation", label: t("team.implementation"), icon: CircleCheckIcon },
                ...(team.custom && team.customCoordination && template.steps.length ? [{ value: "custom" as const, label: t("team.custom") }] : []),
              ]} />
          </header>
          <div className="team-route-canvas">
            <TeamRoute team={team} mode={mode} selectedId={selected} onSelect={select} />
          </div>
        </section>
        <div className="team-roles">
          <header className="team-roles-head">
            <h2>{t("team.rolesTitle")}</h2>
            <p>{t("team.rolesHint")}</p>
            <p className="team-menus-scope">{launchCwd ? t("team.menusProject", { path: launchCwd }) : t("team.menusNoProject")}</p>
          </header>
          <div className="grid gap-2 text-xs">
            <Button variant="outline" className="justify-self-start" size="xs" aria-expanded={shared !== null} onClick={() => {
              setShared(shared === null ? shareTeam(template) : null);
              setInvalid(false);
            }}>{t("team.share")}</Button>
            {shared !== null && <>
              <p className="text-muted-foreground">{t("team.shareHint")}</p>
              <textarea aria-label={t("team.share")} className="rounded-lg border p-2 font-mono" rows={5} readOnly={template.updatedAt !== 0}
                value={shared} onChange={e => { setShared(e.target.value); setInvalid(false); }} />
              {template.updatedAt === 0 && <Button variant="outline" size="xs" disabled={saving} onClick={() => {
                const result = parseTeam(shared, t, agents[0]?.id ?? null);
                if (!result) { setInvalid(true); return; }
                setTemplate({ ...template, ...result });
                setMode("analysis");
                setSelected(null);
                setShared(null);
              }}>{t("team.applyJson")}</Button>}
              {invalid && <p role="alert" className="text-destructive">{t("team.badJson")}</p>}
            </>}
          </div>
          <Group title={t("team.coordination")}>
            {roleCard("coordinator", team.coordinator)}
            <label className="flex items-center gap-2 text-sm"><input type="checkbox" checked={!!team.consensus}
              onChange={e=>{const consensus=e.target.checked;setTeam(tm=>({...tm,consensus}));}}/>{t("team.consensus")}</label>
            <p className="text-xs text-muted-foreground">{t("team.consensusHint")}</p>
          </Group>
          <Group title={t("team.role.specialist")} count={`${team.specialists.length}/${MAX_SPECIALISTS}`} hint={t("team.pinHint")}>
            <div className="team-grid">
              <datalist id="team-types">
                {[...new Set([t("team.kindDesign"),t("team.kindDevelopment"),t("team.kindTesting"),t("team.kindDiagnosis"),...templates.flatMap(t=>Object.values(t.team?.specialistTypes??{}))])].map(name=><option value={name} key={name}/>)}
              </datalist>
              <h4 className="text-xs font-medium">{t(`team.${mode}`)} · {t("team.roles", { n: active.length })}</h4>
              {[...active, ...inactive].map((s, index) => {
                const source = sources.get(specialistKey(template, s.id));
                const eligible = index < active.length;
                const required = eligible && !!team.requiredSpecialists?.includes(s.id);
                return <div className="flex min-w-0 flex-col gap-1" key={s.id}>
                  {index === active.length && <h4 className="mb-1 border-t pt-3 text-xs font-medium text-muted-foreground">{t("team.skippedNode")}</h4>}
                  {roleCard(null,s,{remove:team.specialists.length > 1 ? () => unlink(s.id,true) : undefined})}
                  <div className="flex flex-wrap items-center gap-2 text-xs">
                    <Button size="xs" variant={required ? "default" : "outline"} disabled={!eligible}
                      title={eligible ? t("team.pinHint") : t("team.participation")}
                      aria-pressed={required} onClick={()=>setTeam(tm=>{
                        const required = new Set(tm.requiredSpecialists);
                        if(!required.delete(s.id)) required.add(s.id);
                        return {...tm,requiredSpecialists:[...required]};
                      })}>{t(required ? "team.mustJoin" : "team.pin")}</Button>
                    <label>{t("team.alias")} <input className="team-chip" maxLength={64}
                      placeholder={t("team.aliasHint")} value={team.specialistAliases?.[s.id] ?? ""} onChange={e=>{
                        const value=e.target.value.trimStart().replace(/^@+/,"");
                        setTeam(tm=>{
                          const specialistAliases={...tm.specialistAliases};
                          if(value.trim()) specialistAliases[s.id]=value;
                          else delete specialistAliases[s.id];
                          return {...tm,specialistAliases};
                        });
                      }} /></label>
                    <label>{t("team.specialistType")} <input className="team-chip" list="team-types" maxLength={64}
                      placeholder={t("team.newType")} value={team.specialistTypes?.[s.id] ?? ""} onChange={e=>{
                        const value=e.target.value;
                        setTeam(tm=>{
                          const specialistTypes={...tm.specialistTypes};
                          if(value.trim()) specialistTypes[s.id]=value;
                          else delete specialistTypes[s.id];
                          return {...tm,specialistTypes};
                        });
                      }} /></label>
                  </div>
                  <label className="flex items-center gap-2 text-xs text-muted-foreground">{t("team.participation")}
                    <select className="team-chip" value={team.specialistModes?.[s.id] ?? ""} onChange={e => {
                      const value=e.target.value;
                      setTeam(tm => {
                        const specialistModes={...tm.specialistModes};
                        if(value === "analysis" || value === "implementation" || value === "custom") specialistModes[s.id]=value;
                        else delete specialistModes[s.id];
                        return {...tm,specialistModes};
                      });
                    }}>
                      <option value="">{t("team.bothModes")}</option>
                      <option value="analysis">{t("team.analysis")}</option>
                      <option value="implementation">{t("team.implementation")}</option>
                      <option value="custom">{t("team.custom")}</option>
                    </select>
                  </label>
                  {source && <div className="flex items-center gap-1 text-xs text-primary">
                    <span className="break-words">{t("team.sync",{names:source.names.join(" · ")})}</span>
                    <Button size="xs" variant="ghost" onClick={()=>unlink(s.id,false)}>{t("team.unlink")}</Button>
                  </div>}
                </div>;
              })}
              {available.length > 0 && team.specialists.length < MAX_SPECIALISTS && <select className="team-chip max-w-full" value="" aria-label={t("team.reuse")} onChange={e=>{if(e.target.value) addSpecialist(e.target.value);}}>
                <option value="">{t("team.reuse")}</option>
                {available.map(([key,{step,names,alias,category}])=><option key={key} value={key}>
                  {[step.title, alias && "@" + alias, category, ...names].filter(Boolean).join(" · ")}
                </option>)}
              </select>}
              {team.specialists.length < MAX_SPECIALISTS && (
                <button type="button" className="team-add" onClick={()=>addSpecialist()}>
                  <PlusIcon className="size-4" />{t("team.addSpecialist")}
                </button>
              )}
            </div>
          </Group>
          <Group title={t("team.delivery")}>
            <div className="team-delivery">
              <div>
                <h4><SearchIcon className="size-3.5" />{t("team.analysis")}</h4>
                {roleCard("synthesis", team.synthesis, { inherits: true })}
              </div>
              <div>
                <h4><CircleCheckIcon className="size-3.5" />{t("team.implementation")}</h4>
                {roleCard("author", team.author)}
                {roleCard("verifier", team.verifier)}
                {roleCard("reviewer", team.reviewer)}
                {roleCard("acceptance", team.acceptance)}
              </div>
            </div>
          </Group>
        </div>
      </div>
    </div>
  );
}

function Group({ title, count, hint, children }: { title: string; count?: string; hint?: string; children: React.ReactNode }) {
  return (
    <section className="team-group">
      <h3>{title}{count ? <span className="tabular-nums">{count}</span> : null}</h3>
      {hint ? <p>{hint}</p> : null}
      {children}
    </section>
  );
}

function RoleCard({ step, agents, cwd, selected, inherits, reader, limit, onFocus, patch, remove }: {
  step: WorkflowStep;
  agents: { id: string; name: string }[];
  /** The project the menus are read for, when the user chose one. */
  cwd: string | null;
  selected: boolean;
  inherits?: boolean;
  /** Starts with the narrowest read option the agent offers, unless one is chosen here. */
  reader: boolean;
  /** Shows the role's send-back limit. */
  limit: boolean;
  onFocus: () => void;
  patch: (fields: Partial<WorkflowStep>) => void;
  remove?: () => void;
}) {
  const t = useT();
  const human = step.kind === "human";
  // Settings stay folded; the card says who runs the role in one line.
  const [open, setOpen] = useState(false);
  // Another account of the same agent may offer other models: its menus are read again.
  const account = useStore(s => {
    const agent = s.agents.find(a => a.id === step.agentId);
    return agent ? accountKey(agent) : null;
  });
  const options = useAgentOptions(human || inherits ? null : step.agentId, cwd, account);
  const model = options.find((o) => o.category === "model");
  // Every access control the agent offers, as a sandbox and an approval policy for Codex.
  const access = options
    .filter((o) => isAccessOption(o) && o.id !== "arcoChildSessions")
    .map((o) => localizeOption(o, t));
  const chosen = access.filter((o) => step.options[o.id]).map((o) => o.choices.find((c) => c.value === step.options[o.id])?.name ?? step.options[o.id]!);
  // An unset access never shows the agent's own default: the launch narrows it for readers.
  const unset = t(reader ? "team.readDefault" : "team.agentDefault");
  const pick = (option: ConfigOption, value: string) => {
    const next = { ...step.options };
    if (value) next[option.id] = value;
    else delete next[option.id];
    patch({ options: next });
  };
  const chip = (option: ConfigOption, fallback: string) => (
    <select key={option.id} className="team-chip" aria-label={`${option.name} · ${step.title}`} value={step.options[option.id] ?? ""}
      onChange={(e) => pick(option, e.target.value)}>
      <option value="">{fallback}</option>
      {option.choices.map((c) => <option key={c.value} value={c.value}>{c.name}</option>)}
    </select>
  );
  return (
    <article id={`team-role-${step.id}`} className={cn("team-card", selected && "team-selected", human && "team-human")} onFocusCapture={onFocus}>
      <div className="flex items-center gap-2">
        <WorkflowMark agent={human ? null : inherits ? null : step.agentId ?? "bot"} />
        <input className="team-name" aria-label={t("workflow.stepTitle")} title={step.title} value={step.title} onChange={(e) => patch({ title: e.target.value })} />
        {!human && !inherits ? (
          <Button size="xs" variant="ghost-muted" aria-expanded={open} onClick={() => setOpen(!open)}>
            {t("team.settings")}<ChevronDownIcon className={cn("size-3.5 transition-transform", open && "rotate-180")} />
          </Button>
        ) : null}
        {remove ? <Button size="icon-xs" variant="ghost-muted" aria-label={`${t("team.removeSpecialist")} · ${step.title}`} title={t("team.removeSpecialist")} onClick={remove}><XIcon /></Button> : null}
      </div>
      {!open && !human && !inherits ? (
        <p className="team-summary">
          {[agents.find((a) => a.id === step.agentId)?.name ?? step.agentId, model ? (step.options[model.id] ? model.choices.find((c) => c.value === step.options[model.id])?.name ?? step.options[model.id] : t("team.savedModel")) : null,
            chosen.length ? chosen.join(" · ") : unset,
            limit ? `${t("workflow.sendBackLimit")} ${step.sendBackLimit}` : null].filter(Boolean).join(" · ")}
        </p>
      ) : null}
      <div className={cn("team-chips", !open && !human && !inherits && "hidden")}>
        {human ? <span className="team-note">{t("team.you")}</span>
          : inherits ? <span className="team-note">{t("team.sameAsCoordinator")}</span>
          : <>
            <select className="team-chip team-agent" aria-label={`${t("workflow.agent")} · ${step.title}`} value={step.agentId ?? ""}
              onChange={(e) => patch({ agentId: e.target.value, options: {} })}>
              {!step.agentId && <option disabled value="">{t("workflow.agent")}</option>}
              {step.agentId && !agents.some((a) => a.id === step.agentId) && <option value={step.agentId}>{step.agentId}</option>}
              {agents.map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
            </select>
            {model ? chip(model, t("team.savedModel")) : null}
            {access.map((o) => chip(o, unset))}
          </>}
        {limit ? (
          <label className="team-note gap-1.5">
            {t("workflow.sendBackLimit")}
            <input type="number" min={0} max={MAX_SEND_BACK_LIMIT} className="w-9 bg-transparent text-end font-semibold tabular-nums text-foreground outline-none"
              aria-label={`${t("workflow.sendBackLimit")} · ${step.title}`} value={step.sendBackLimit}
              onChange={(e) => {
                const value = e.currentTarget.valueAsNumber;
                if (Number.isInteger(value) && value >= 0 && value <= MAX_SEND_BACK_LIMIT) patch({ sendBackLimit: value });
              }} />
          </label>
        ) : null}
      </div>
      <textarea className="team-brief" rows={2} aria-label={`${t("team.brief")} · ${step.title}`} placeholder={t("team.brief")}
        value={step.prompt} onChange={(e) => patch({ prompt: e.target.value })} />
    </article>
  );
}

/** JSON with sorted keys: the order of the host's fields says nothing about a change. */
function stable(value: unknown): string {
  return JSON.stringify(value, (_, v: unknown) => v && typeof v === "object" && !Array.isArray(v)
    ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
    : v);
}
