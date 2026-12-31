import { lazy, memo, Suspense, useState } from "react";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import type { TeamRoute } from "~/api/bindings/TeamRoute";
import { LayersIcon, PlusIcon, TreeStructureIcon } from "~/components/icons";
import { Menu, MenuGroupLabel, MenuItem, MenuPopup, MenuSeparator, MenuTrigger, Tip } from "../ui/overlay";
import { Spinner } from "../ui/primitives";
import { useT } from "~/i18n";
import { actions, useStore } from "~/state/store";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { NEW_FLOW_ROUTE, NEW_TEAM_ROUTE } from "../workflow/team";
import { composerControlClass } from "./OptionPicker";

const StartPanel = lazy(() => import("../workflow/TemplateEditor").then((m) => ({ default: m.StartPanel })));

export const WorkflowPicker = memo(function WorkflowPicker({ cwd, draftKey }: { cwd: string; draftKey: string }) {
  const t = useT();
  const [selected, select] = useState<WorkflowTemplate | null>(null);
  const [route, setRoute] = useState<TeamRoute>("adaptive");
  const templates = useWorkflows((s) => s.templates);
  const loading = useWorkflows((s) => s.loading);
  const connected = useStore((s) => s.connection === "open");
  const team = templates.find((item) => item.team);
  return <>
    <Menu onOpenChange={(open) => { if (open) void workflowActions.load(); }}>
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
            <MenuItem key={mode} onClick={() => { setRoute(mode); select(team); }}>
              <LayersIcon />{t(`team.${mode}`)}
            </MenuItem>)}
          <MenuSeparator />
        </>}
        {[true,false].map((team) => {
          const rows = templates.filter((item) => !!item.team === team);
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
      <StartPanel template={selected} initialCwd={cwd} draftText={useStore.getState().drafts[draftKey]?.text} initialRoute={route}
        initialMode={route === "direct" ? "implementation" : "analysis"} onClose={() => select(null)} />
    </Suspense>}
  </>;
});
