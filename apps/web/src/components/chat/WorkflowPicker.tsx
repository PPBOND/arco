import { lazy, memo, Suspense, useMemo, useState } from "react";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { TeamRoute } from "~/api/bindings/TeamRoute";
import { LayersIcon, PlusIcon, TreeStructureIcon } from "~/components/icons";
import { Menu, MenuGroupLabel, MenuItem, MenuPopup, MenuSeparator, MenuTrigger, Tip } from "../ui/overlay";
import { Spinner } from "../ui/primitives";
import { useT } from "~/i18n";
import { actions, useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { specialistSources, specialistRoster, canConsult, NEW_FLOW_ROUTE, NEW_TEAM_ROUTE } from "../workflow/team";
import { composerControlClass } from "./OptionPicker";

const StartPanel = lazy(() => import("../workflow/TemplateEditor").then((m) => ({ default: m.StartPanel })));

export const WorkflowPicker = memo(function WorkflowPicker({ cwd, draftKey }: { cwd: string; draftKey: string }) {
  const t = useT();
  const [selected, select] = useState<WorkflowTemplate | null>(null);
  const originThreadId = draftKey !== "new" && !draftKey.startsWith("child:") ? draftKey : undefined;
  const [specialistId, setSpecialist] = useState<string>();
  const [query, setQuery] = useState("");
  const [route, setRoute] = useState<TeamRoute>("adaptive");
  const templates = useWorkflows((s) => s.templates);
  const loading = useWorkflows((s) => s.loading);
  const connected = useStore((s) => s.connection === "open");
  const team = templates.find((item) => item.team && !item.team.profileOnly);
  const consultAvailable = !!team?.team && canConsult(team.team);
  const hasAnalysts = !!team?.team && specialistRoster(team.team, "analysis").length > 0;
  const directory = useMemo(() => originThreadId ? [...specialistSources(templates)] : [], [templates, originThreadId]);
  const search = query.trim().replace(/^@/, "").toLowerCase();
  const matches = directory.filter(([, { step, alias, category }]) =>
    !search || [step.title, alias, category].some(value => value?.toLowerCase().includes(search)));
  return <>
    <Menu onOpenChange={(open) => { if (open) { setQuery(""); void workflowActions.load(); } }}>
      <Tip label={t("team.collab")}>
        <MenuTrigger disabled={!connected} className={composerControlClass} aria-label={t("team.collab")}>
          <LayersIcon /><span className="hidden md:inline">{t("team.collab")}</span>
        </MenuTrigger>
      </Tip>
      <MenuPopup className="max-h-[50dvh] w-64 max-w-[90vw] overflow-y-auto" align="start" side="top">
        {loading && !templates.length && <MenuGroupLabel>{t("common.loading")}</MenuGroupLabel>}
        {team && <>
          <MenuGroupLabel>{team.name}</MenuGroupLabel>
          {(["consult","parallel_review","delegate","direct"] as const).map((mode) =>
            <MenuItem key={mode} disabled={mode === "consult" ? !consultAvailable : mode !== "direct" && !hasAnalysts} onClick={() => { setRoute(mode); select(team); }}>
              <LayersIcon />{t(mode === "consult" && !consultAvailable ? "team.consultMinimum" : `team.${mode}`)}
            </MenuItem>)}
          <MenuSeparator />
        </>}
        {directory.length > 0 && <>
          <MenuGroupLabel>{t("team.role.specialist")}</MenuGroupLabel>
          <input className="mb-1 h-8 w-full rounded-md border px-2 text-sm" value={query}
            aria-label={t("sidebar.search") + " · " + t("team.role.specialist")} placeholder={t("team.aliasHint")}
            onChange={e => setQuery(e.target.value)} onKeyDown={e => {
              if (e.nativeEvent.isComposing || !["ArrowDown", "ArrowUp", "Escape", "Tab"].includes(e.key)) e.stopPropagation();
            }} />
          {!matches.length && <MenuGroupLabel>{t("find.noResults")}</MenuGroupLabel>}
          {matches.map(([key, { template, step, alias, category, names }]) => {
            const title = [step.title, alias && "@" + alias, category].filter(Boolean).join(" · ");
            const details = [step.options.model || step.agentId, ...names].filter(Boolean).join(" · ");
            return <MenuItem key={key} title={title + " · " + details} onClick={() => { setSpecialist(step.id); setRoute("adaptive"); select(template); }}>
              <span className="min-w-0"><span className="block truncate">{title}</span>
                <span className="block truncate text-xs text-muted-foreground">{details}</span></span>
            </MenuItem>;
          })}
          <MenuSeparator />
        </>}
        {[true,false].map((team) => {
          const rows = templates.filter((item) => !item.team?.profileOnly && !!item.team === team);
          return <div key={String(team)}>
            <MenuGroupLabel>{t(team ? "team.entry" : "workflow.templates")}</MenuGroupLabel>
            {rows.map((item) => <MenuItem key={item.id} onClick={() => { setRoute("adaptive"); select(item); }}>
              {team ? <LayersIcon /> : <TreeStructureIcon />}<span className="truncate">{item.name}</span>
            </MenuItem>)}
            <MenuItem onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: team ? NEW_TEAM_ROUTE : NEW_FLOW_ROUTE })}>
              <PlusIcon />{t(team ? "team.newTeam" : "workflow.newTemplate")}
            </MenuItem>
            {team && <MenuSeparator />}
          </div>;
        })}
      </MenuPopup>
    </Menu>
    {selected && <Suspense fallback={<Spinner className="size-4" />}>
      <StartPanel template={selected} initialCwd={cwd} originThreadId={originThreadId} specialistId={specialistId} pinned={!!originThreadId} draftText={useStore.getState().drafts[draftKey]?.text} initialRoute={route}
        initialMode={specialistId ? "custom" : route === "direct" ? "implementation" : "analysis"} onClose={() => { select(null); setSpecialist(undefined); }} />
    </Suspense>}
  </>;
});
