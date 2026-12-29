import { ChevronDownIcon, PlusIcon, TreeStructureIcon, FolderGit2Icon, FolderIcon, FolderXIcon, GitBranchPlusIcon, LogInIcon, RefreshCwIcon, SettingsIcon, SlidersHorizontalIcon } from "~/components/icons";
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import type { WorkflowTemplate } from "~/api/bindings/WorkflowTemplate";
import { useWorkflows, workflowActions } from "~/state/workflows";
import { client } from "~/api/client";
import type { AgentInfo, ConfigOption, GitBranchesResult, SlashCommand, WorktreeInfo, WorktreesResult } from "~/api/types";
import { useT } from "~/i18n";
import { harnessName, lacks, takesServices } from "~/lib/agents";
import { basename, samePath, shortVersion, tildePath } from "~/lib/format";
import { cn } from "~/lib/utils";
import { getPrefs, rememberAgentOption, resolveSavedAgentOptions, savePrefs, usePrefs } from "~/state/prefs";
import { actions, useReadOnlyHost, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { AgentIcon } from "../AgentIcon";
import { AgentSignIn } from "../AgentAccount";
import { FolderBrowser } from "../FolderBrowser";
import { MobileSidebarButton, useSidebarCollapsed } from "../Shell";
import { isQuickChatFolder, isScratchOrTempPath } from "../sidebar/Sidebar";
import { Menu, MenuGroupLabel, MenuItem, MenuPopup, MenuRadioGroup, MenuRadioItem, MenuSeparator, MenuTrigger } from "../ui/overlay";
import { Spinner } from "../ui/primitives";
import { Composer } from "./Composer";
import { hasModelChoices } from "./historyOptions";
import { ProjectPicker, projectActivityAt } from "./ProjectPicker";
import { composerControlClass } from "./OptionPicker";
import { isDangerChoice } from "./composerOptions";

const StartPanel = lazy(() => import("../workflow/TemplateEditor").then((m) => ({ default: m.StartPanel })));

function WorkflowPicker({ cwd }: { cwd: string | null }) {
  const t = useT();
  const templates = useWorkflows((s) => s.templates);
  const loading = useWorkflows((s) => s.loading);
  const [selected, select] = useState<WorkflowTemplate | null>(null);
  return (
    <div className="mt-3 flex justify-center max-sm:justify-start">
      <Menu onOpenChange={(open) => { if (open) void workflowActions.load(); }}>
        <MenuTrigger className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border bg-background px-3 text-sm hover:bg-muted">
          <TreeStructureIcon className="size-4 text-primary" />{t("workflow.templates")}<ChevronDownIcon className="size-3 opacity-70" />
        </MenuTrigger>
        <MenuPopup className="max-h-[45dvh] w-64 max-w-[90vw] overflow-y-auto" align="center">
          {loading && !templates.length ? <MenuGroupLabel>{t("common.loading")}</MenuGroupLabel> : null}
          {templates.map((template) => (
            <MenuItem key={template.id} onClick={() => select(template)}>
              <TreeStructureIcon className="size-4" /><span className="truncate">{template.name}</span>
            </MenuItem>
          ))}
          {templates.length > 0 && <MenuSeparator />}
          <MenuItem onClick={() => actions.navigate({ view: "workflow", runId: null, templateId: "new" })}>
            <PlusIcon className="size-4" />{t("workflow.newTemplate")}
          </MenuItem>
        </MenuPopup>
      </Menu>
      {selected && <Suspense fallback={<Spinner className="size-4" />}>
        <StartPanel template={selected} initialCwd={cwd} onClose={() => select(null)} />
      </Suspense>}
    </div>
  );
}


function usable(agent: AgentInfo) {
  return agent.installed && !agent.error;
}

export function NewThread({ projectPath, agentId: routeAgent, parentId }: { projectPath: string | null; agentId: string | null; parentId?: string }) {
  const t = useT();
  const parentTitle = useStore((s) => parentId && s.threads[parentId]?.title);
  // The parent view releases its subscription before agents.options resolves.
  const [parent] = useState(() => {
    const thread = parentId && useStore.getState().open[parentId];
    return thread && thread.summary.live ? { summary: thread.summary, options: thread.options } : null;
  });
  const agents = useStore((s) => s.agents);
  const agentsLoading = useStore((s) => s.agentsLoading);
  const settings = useStore((s) => s.settings);
  const projects = useStore((s) => s.projects);
  const home = useStore((s) => s.app?.homeDir);
  const app = useStore((s) => s.app);
  const [agentId, setAgentId] = useState<string | null>(routeAgent ?? getPrefs().lastAgent ?? null);
  const isEnabled = (id: string) => settings?.agents[id]?.enabled !== false;
  const enabledInstalled = agents.filter((a) => isEnabled(a.id) && a.installed);
  const pickerAgents = enabledInstalled.length > 0 ? enabledInstalled : agents.filter((a) => isEnabled(a.id));
  const [baseOptions, setBaseOptions] = useState<ConfigOption[]>([]);
  const [commands, setCommands] = useState<SlashCommand[]>([]);
  const [overrides, setOverrides] = useState<Record<string, string>>({});
  const [defaults, setDefaults] = useState<Record<string, string>>({});
  const [needsSession, setNeedsSession] = useState(false);
  const [loadingOptions, setLoadingOptions] = useState(false);
  const [optionsReadyFor, setOptionsReadyFor] = useState<string | null>(null);
  const [defaultModelAcceptedFor, setDefaultModelAcceptedFor] = useState<string | null>(null);
  const [browsing, setBrowsing] = useState(false);
  const bypassMemoryScope = usePrefs((s) => s.bypassMemoryScope);
  const activityDays = usePrefs((s) => s.sidebarActivityDays);
  const reqSeqRef = useRef(0);

  const selectCwd = (next: string | null) => {
    actions.navigate({ view: "new", projectPath: next, agentId: routeAgent }, true);
  };
  useEffect(() => {
    if (routeAgent) setAgentId(routeAgent);
  }, [routeAgent]);

  const agent =
    agents.find((a) => a.id === agentId && isEnabled(a.id) && usable(a)) ??
    agents.find((a) => isEnabled(a.id) && usable(a) && a.auth.state !== "required") ??
    agents.find((a) => isEnabled(a.id) && usable(a)) ??
    agents.find((a) => a.id === agentId && usable(a)) ??
    agents.find((a) => usable(a) && a.auth.state !== "required") ??
    agents.find(usable);
  const visibleProjects = useMemo(() => {
    return projects
      .filter((p) => p.exists && !p.hidden && !isScratchOrTempPath(p.path) && !isQuickChatFolder(p.path, projects, app))
      .sort((a, b) => {
        const pinnedDiff = Number(b.pinned) - Number(a.pinned);
        if (pinnedDiff !== 0) return pinnedDiff;
        const activityDiff = (projectActivityAt(b) ?? 0) - (projectActivityAt(a) ?? 0);
        if (activityDiff !== 0) return activityDiff;
        return a.name.localeCompare(b.name, undefined, { sensitivity: "base" }) || a.path.localeCompare(b.path);
      });
  }, [projects, app]);
  const selectedProject = useMemo(
    () => (projectPath ? projects.find((p) => samePath(p.path, projectPath)) : undefined),
    [projectPath, projects],
  );
  const effectiveCwd = selectedProject?.path ?? projectPath;
  const missingFolder = !!selectedProject && !selectedProject.exists;
  const selectedName = effectiveCwd ? (selectedProject?.name ?? (basename(effectiveCwd) || tildePath(effectiveCwd, home))) : null;
  const duplicateProjectName = useMemo(
    () => !!selectedName && visibleProjects.filter((p) => p.name.toLowerCase() === selectedName.toLowerCase()).length > 1,
    [selectedName, visibleProjects],
  );
  const optionContext = JSON.stringify([agent?.id, agent?.version, effectiveCwd, parentId]);
  const realProjectCwd = effectiveCwd && !isScratchOrTempPath(effectiveCwd) && !isQuickChatFolder(effectiveCwd, projects, app) ? effectiveCwd : null;
  const permissionCwd = effectiveCwd ?? (app?.dataDir ? `${app.dataDir}/scratch` : null);
  const worktreeCwd = !parentId && effectiveCwd && !missingFolder && !isQuickChatFolder(effectiveCwd, projects, app) ? effectiveCwd : null;
  const worktrees = useStore((s) => {
    if (!worktreeCwd) return undefined;
    const direct = s.worktrees[worktreeCwd];
    if (direct) return direct;
    return Object.values(s.worktrees).find((result) => result.worktrees.some((wt) => samePath(wt.path, worktreeCwd)));
  });

  useEffect(() => {
    if (worktreeCwd) void actions.refreshWorktrees(worktreeCwd);
  }, [worktreeCwd]);

  const [newWorktree, setNewWorktree] = useState(false);
  const [worktreeBase, setWorktreeBase] = useState<string | null>(null);
  // A worktree made for a start that then failed is reused when the same start is retried.
  const createdWorktree = useRef<{ key: string; path: string } | null>(null);
  useEffect(() => {
    setWorktreeBase(null);
  }, [effectiveCwd]);

  const worktreeFor = async (cwd: string) => {
    const key = JSON.stringify([cwd, worktreeBase]);
    if (createdWorktree.current?.key === key) return createdWorktree.current.path;
    try {
      const { path } = await client().request("workspace.createWorktree", { cwd, ...(worktreeBase ? { base: worktreeBase } : {}) });
      createdWorktree.current = { key, path };
      void actions.refreshWorktrees(cwd);
      return path;
    } catch (error) {
      throw new Error(`${t("worktree.createFailed")}: ${errorMessage(error)}`);
    }
  };

  const hydrateLoadedOptions = (
    targetAgentId: string,
    targetCwd: string | null,
    targetPermissionCwd: string | null,
    result: { options: ConfigOption[]; commands: SlashCommand[]; needsSession?: boolean },
    seq: number,
    prepareModel = false,
  ) => {
    setBaseOptions(result.options);
    const baseDefaults = Object.fromEntries(result.options.map((option) => [option.id, option.currentValue]));
    setDefaults(baseDefaults);
    setCommands(result.commands);
    setNeedsSession(!!result.needsSession);
    const initialOptions = (options: ConfigOption[]) => {
      const saved = resolveSavedAgentOptions(targetAgentId, targetPermissionCwd, options, bypassMemoryScope);
      if (!parent || parent.summary.agentId !== targetAgentId ||
          !targetCwd || parent.summary.cwd !== targetCwd) return saved;
      for (const option of options) {
        if (option.category !== "mode" && !/sandbox|approval|permission|access|bypass/i.test(option.id)
          && !option.choices.some((choice) => choice.danger)) continue;
        const from = parent.options.find((entry) => entry.id === option.id && entry.category === option.category);
        if (!from) continue;
        const choice = option.choices.find((entry) => entry.value === from.currentValue);
        if (choice && (!isDangerChoice(option, choice) || saved[option.id] === choice.value)) {
          saved[option.id] = choice.value;
        } else delete saved[option.id];
      }
      return saved;
    };
    const saved = initialOptions(result.options);
    setOverrides(saved);

    const modelOption = result.options.find((option) => option.category === "model");
    const savedModel = modelOption ? saved[modelOption.id] : undefined;
    if (!modelOption || !savedModel || savedModel === modelOption.currentValue) return;

    return client()
      .request("agents.options", {
        agentId: targetAgentId,
        ...(targetCwd ? { cwd: targetCwd } : {}),
        selected: { [modelOption.id]: savedModel },
        ...(prepareModel ? { prepare: true } : {}),
      })
      .then((modelResult) => {
        if (reqSeqRef.current !== seq) return;
        if (modelResult.needsSession) {
          setNeedsSession(true);
          setBaseOptions((current) => {
            const options = new Map(current.filter((option) => option.category !== "thought_level").map((option) => [option.id, option]));
            for (const option of modelResult.options) {
              if (option.category !== "model") options.set(option.id, option);
            }
            return [...options.values()];
          });
          return;
        }
        const selectedModel = modelResult.options.find((option) => option.category === "model");
        if (selectedModel?.currentValue !== savedModel) {
          setBaseOptions(modelResult.options);
          setDefaults(Object.fromEntries(modelResult.options.map((option) => [option.id, option.currentValue])));
          const available = initialOptions(modelResult.options);
          if (selectedModel) delete available[selectedModel.id];
          for (const option of modelResult.options) {
            if (option.category === "thought_level") delete available[option.id];
          }
          setOverrides(available);
          return;
        }
        setBaseOptions(modelResult.options);
        setDefaults((current) => {
          const nextDefaults = { ...current };
          for (const option of modelResult.options) {
            if (option.category !== "model") nextDefaults[option.id] = option.currentValue;
          }
          return nextDefaults;
        });
        const mergedSaved = resolveSavedAgentOptions(targetAgentId, targetPermissionCwd, modelResult.options, bypassMemoryScope);
        setOverrides((current) => {
          const updated = { ...current };
          for (const option of modelResult.options.filter((option) => option.category === "thought_level")) {
            delete updated[option.id];
            const value = mergedSaved[option.id];
            if (value) updated[option.id] = value;
          }
          return updated;
        });
      })
      .catch((error) => {
        if (reqSeqRef.current !== seq) return;
        setNeedsSession(true);
        if (prepareModel) toast.error(errorMessage(error));
      });
  };

  useEffect(() => {
    const seq = ++reqSeqRef.current;
    if (!agent || agent.auth.state === "required" || missingFolder) {
      setBaseOptions([]);
      setDefaults({});
      setCommands([]);
      setOverrides({});
      setNeedsSession(false);
      setLoadingOptions(false);
      return;
    }
    setLoadingOptions(true);
    setBaseOptions([]);
    setDefaults({});
    setCommands([]);
    setNeedsSession(false);
    setOverrides({});
    client()
      .request("agents.options", { agentId: agent.id, ...(effectiveCwd ? { cwd: effectiveCwd } : {}) })
      .then((result) => {
        if (reqSeqRef.current !== seq) return;
        return hydrateLoadedOptions(agent.id, effectiveCwd, permissionCwd, result, seq);
      })
      .catch(() => {
        if (reqSeqRef.current === seq) setNeedsSession(true);
      })
      .finally(() => {
        if (reqSeqRef.current === seq) {
          setOptionsReadyFor(optionContext);
          setLoadingOptions(false);
        }
      });
  }, [agent?.id, agent?.auth.state, agent?.version, effectiveCwd, permissionCwd, bypassMemoryScope, missingFolder, parentId]);

  const options = useMemo(
    () =>
      baseOptions.map((option) => {
        const value = overrides[option.id];
        return value && option.choices.some((choice) => choice.value === value) ? { ...option, currentValue: value } : option;
      }),
    [baseOptions, overrides],
  );
  const model = options.find((option) => option.category === "model");
  const retryModel = agent && agent.kind !== "acp" && !model?.choices.length && optionsReadyFor === optionContext;
  const modelMemory = agent && getPrefs().agentOptions?.[agent.id];
  const savedModel = modelMemory && (modelMemory.model ?? modelMemory.options?.[model?.id ?? "model"]);
  const missingModel = !!savedModel && model?.currentValue !== savedModel && defaultModelAcceptedFor !== optionContext;

  const prepareOptions = () => {
    if (!agent) return;
    const seq = ++reqSeqRef.current;
    setLoadingOptions(true);
    client()
      .request("agents.options", { agentId: agent.id, ...(effectiveCwd ? { cwd: effectiveCwd } : {}), prepare: true })
      .then((result) => {
        if (reqSeqRef.current !== seq) return;
        if (agent.kind !== "acp" && !hasModelChoices(result.options)) {
          toast.error(t("composer.noModels"));
        }
        return hydrateLoadedOptions(agent.id, effectiveCwd, permissionCwd, result, seq, true);
      })
      .catch((error) => {
        if (reqSeqRef.current === seq) toast.error(errorMessage(error));
      })
      .finally(() => {
        if (reqSeqRef.current === seq) setLoadingOptions(false);
      });
  };

  const changeOption = (optionId: string, value: string) => {
    const changed = baseOptions.find((option) => option.id === optionId);
    if (!agent || !changed) return;
    if (changed.category !== "model") {
      setOverrides((current) => ({ ...current, [optionId]: value }));
      rememberAgentOption(agent.id, permissionCwd, changed, value, defaults[optionId], model?.currentValue, bypassMemoryScope);
      return;
    }
    const seq = ++reqSeqRef.current;
    setLoadingOptions(true);
    client()
      .request("agents.options", {
        agentId: agent.id,
        ...(effectiveCwd ? { cwd: effectiveCwd } : {}),
        selected: { [optionId]: value },
        prepare: true,
      })
      .then((result) => {
        if (reqSeqRef.current !== seq) return;
        const applied = result.options.find((option) => option.id === optionId);
        if (result.needsSession || applied?.currentValue !== value) throw new Error(t("composer.modelUnavailable"));
        setDefaultModelAcceptedFor(null);
        rememberAgentOption(agent.id, permissionCwd, changed, value, defaults[optionId], value, bypassMemoryScope);
        setBaseOptions(result.options);
        setCommands(result.commands);
        setNeedsSession(false);
        setDefaults((current) => {
          const nextDefaults = { ...current };
          for (const option of result.options) {
            if (option.category !== "model" || !(option.id in nextDefaults)) nextDefaults[option.id] = option.currentValue;
          }
          return nextDefaults;
        });
        const rememberedForModel = resolveSavedAgentOptions(agent.id, permissionCwd, result.options, bypassMemoryScope);
        setOverrides((current) => {
          const kept: Record<string, string> = {};
          for (const [id, chosen] of Object.entries(current)) {
            const option = result.options.find((o) => o.id === id);
            if (option?.choices.some((choice) => choice.value === chosen)) kept[id] = chosen;
          }
          for (const option of result.options) {
            if (option.category === "thought_level") {
              const savedLevel = rememberedForModel[option.id];
              if (savedLevel) kept[option.id] = savedLevel;
              else delete kept[option.id];
            }
          }
          kept[optionId] = value;
          return kept;
        });
      })
      .catch((error) => {
        if (reqSeqRef.current === seq) toast.error(errorMessage(error));
      })
      .finally(() => {
        if (reqSeqRef.current === seq) setLoadingOptions(false);
      });
  };

  const chooseProject = async (path: string) => {
    try {
      const added = await actions.addProject(path);
      selectCwd(added.path);
    } catch (error) {
      toast.error(errorMessage(error));
    }
  };

  const needsSignIn = agent?.auth.state === "required";
  // A host with an older Arco starts conversations of other devices only in its known projects, and
  // makes no worktrees for them.
  const limited = useReadOnlyHost();
  const unknownFolder = limited && !!effectiveCwd && !selectedProject;
  const worktreeSource = !limited && effectiveCwd && !missingFolder && worktrees?.isRepo ? effectiveCwd : null;
  const sendBlocked = needsSignIn ? t(lacks(agent.id))
    : unknownFolder ? t("remote.knownProject")
      : missingFolder ? t("sidebar.missing")
        : loadingOptions || optionsReadyFor !== optionContext ? t("common.loading")
          : missingModel ? t("composer.modelUnavailable") : null;
  const agentName = agent?.name ?? "";
  const sidebarCollapsed = useSidebarCollapsed();

  return (
    <div className="flex min-h-0 min-w-0 flex-1 flex-col">
      <header
        className={cn("flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 px-(--workspace-gutter)", !sidebarCollapsed && "md:hidden")}
      >
        <MobileSidebarButton />
      </header>
      <div className="flex min-h-0 flex-1 flex-col justify-center overflow-y-auto px-(--workspace-gutter) pb-[calc(1rem+env(safe-area-inset-bottom))] max-sm:justify-end">
        <div className="mx-auto mb-6 w-full max-w-(--chat-content-max-width) text-center max-sm:mb-4 max-sm:text-left">
          {parentId ? (
            <>
              <h1 className="text-2xl font-semibold tracking-tight">{t("thread.newChild")}</h1>
              <button type="button" className="mt-2 max-w-full cursor-pointer truncate text-sm text-primary hover:underline"
                onClick={() => actions.navigate({ view: "thread", threadId: parentId }, true)}>
                ← {parentTitle || t("thread.openParent")}
              </button>
              <p className="mt-1 text-xs text-muted-foreground">{t("thread.childHint")}</p>
            </>
          ) : effectiveCwd && selectedName ? (
            <>
              <h1
                title={tildePath(effectiveCwd, home)}
                className="inline-flex max-w-full items-center justify-center gap-2.5 text-2xl font-semibold tracking-tight text-foreground max-sm:justify-start max-sm:text-xl"
              >
                {selectedProject && !selectedProject.exists ? (
                  <FolderXIcon className="size-7 shrink-0 text-muted-foreground/70 max-sm:size-6" />
                ) : null}
                <span className="min-w-0 truncate">{t("new.askIn", { project: selectedName })}</span>
              </h1>
              {duplicateProjectName ? (
                <p className="mt-1 truncate font-mono text-xs text-muted-foreground/75">{tildePath(effectiveCwd, home)}</p>
              ) : null}
            </>
          ) : (
            <h1 className="text-2xl font-semibold tracking-tight text-foreground max-sm:text-xl">{t("new.ask")}</h1>
          )}
          {!parentId && <WorkflowPicker key={effectiveCwd} cwd={effectiveCwd} />}
        </div>
        {needsSignIn && agent ? <SignInCard key={agent.id} agent={agent} /> : null}
        <Composer
          draftKey={parentId ? `child:${parentId}` : "new"}
          agentName={agentName}
          cwd={effectiveCwd}
          options={options}
          defaultOptions={defaults}
          commands={commands}
          onOptionChange={changeOption}
          onSubmit={async (content) => {
            if (!agent) return;
            const changed: Record<string, string> = {};
            for (const [id, value] of Object.entries(overrides)) {
              const option = options.find((o) => o.id === id);
              if (option?.currentValue === value && (value !== defaults[id] || (parentId && option.category === "mode"))) {
                changed[id] = value;
              }
            }
            const cwd = newWorktree && worktreeSource ? await worktreeFor(worktreeSource) : (effectiveCwd ?? "");
            savePrefs({ lastAgent: agent.id, ...(realProjectCwd ? { lastProject: realProjectCwd } : {}) });
            await actions.start(agent.id, cwd, content, changed, parentId);
            createdWorktree.current = null;
          }}
          imageInput={agent?.capabilities.imageInput ?? false}
          agent={agent}
          readOnly={!agent}
          alone={!!parentId}
          sendBlocked={sendBlocked}
          placeholder={t("composer.placeholderNew", { agent: agentName || t("composer.agent") })}
          autoFocus
          leading={
            <>
              <AgentPicker
                agents={pickerAgents.length > 0 ? pickerAgents : agents}
                current={agent}
                loading={agentsLoading}
                onChange={setAgentId}
              />
              {loadingOptions ? <Spinner className="mx-1.5 size-3.5 text-muted-foreground" /> : null}
              {(needsSession || retryModel) && !loadingOptions && agent && !needsSignIn && !missingFolder ? (
                <button
                  type="button"
                  onClick={prepareOptions}
                  className={composerControlClass}
                >
                  <SlidersHorizontalIcon />
                  <span>{t(retryModel ? "composer.model" : "composer.loadOptions")}</span>
                </button>
              ) : null}
              {missingModel && !loadingOptions && !needsSignIn ? (
                <button
                  type="button"
                  title={t("composer.modelUnavailable")}
                  onClick={() => setDefaultModelAcceptedFor(optionContext)}
                  className={composerControlClass}
                >
                  {t("composer.useDefaultModel")}
                </button>
              ) : null}
            </>
          }
          below={parentId ? <span className="truncate text-xs text-muted-foreground">{effectiveCwd}</span> : (
            <div className="flex min-w-0 flex-wrap items-center gap-1">
              <ProjectPicker
                projects={visibleProjects}
                allProjects={projects}
                value={effectiveCwd}
                home={home}
                activityDays={activityDays}
                onChange={selectCwd}
                onAddFolder={() => setBrowsing(true)}
              />
              {effectiveCwd && !missingFolder && worktrees?.isRepo && worktrees.worktrees.length > 1 ? (
                <WorktreePicker result={worktrees} cwd={effectiveCwd} home={home} onChange={selectCwd} />
              ) : null}
              {worktreeSource ? (
                <NewWorktreePicker
                  cwd={worktreeSource}
                  enabled={newWorktree}
                  base={worktreeBase}
                  onEnabledChange={setNewWorktree}
                  onBaseChange={setWorktreeBase}
                />
              ) : null}
            </div>
          )}
        />
      </div>
      <FolderBrowser open={browsing} onOpenChange={setBrowsing} onChoose={(path) => void chooseProject(path)} />
    </div>
  );
}

function AgentPicker({
  agents,
  current,
  loading,
  onChange,
}: {
  agents: AgentInfo[];
  current: AgentInfo | undefined;
  loading: boolean;
  onChange: (id: string) => void;
}) {
  const t = useT();
  return (
    <Menu>
      <MenuTrigger className={cn(composerControlClass, "max-w-[8rem]")} aria-label={t("composer.agent")}>
        {current ? <AgentIcon agentId={current.id} className="size-4 shrink-0" /> : loading ? <Spinner className="size-3.5 shrink-0" /> : null}
        <span className="min-w-0 truncate">{current?.name ?? (loading ? t("composer.detectingAgents") : t("composer.agent"))}</span>
        <ChevronDownIcon className="-me-1 size-3 opacity-70" />
      </MenuTrigger>
      <MenuPopup side="top" align="start" className="w-72">
        <MenuGroupLabel>{t("composer.agent")}</MenuGroupLabel>
        {agents.length === 0 ? (
          <div className="flex items-center gap-2 px-2.5 py-2 text-xs text-muted-foreground">
            {loading ? <Spinner className="size-3.5 shrink-0" /> : null}
            <span>{t(loading ? "composer.detectingAgents" : "composer.noAgentsFound")}</span>
          </div>
        ) : (
          <MenuRadioGroup value={current?.id ?? ""} onValueChange={(value) => onChange(String(value))}>
            {agents.map((agent) => {
              const unavailable = !agent.installed || !!agent.error;
              return (
                <MenuRadioItem key={agent.id} value={agent.id} disabled={unavailable} className="items-start py-1.5">
                  <AgentIcon agentId={agent.id} className="mt-0.5" />
                  <span className="flex min-w-0 flex-col">
                    <span className="flex items-center gap-1.5">
                      <span className="truncate">{agent.name}</span>
                      {agent.version ? <span className="truncate text-xs text-muted-foreground tabular-nums" title={agent.version}>{shortVersion(agent.version)}</span> : null}
                    </span>
                    {unavailable ? (
                      <span className="line-clamp-2 text-xs text-muted-foreground">{agent.error ?? t("composer.unavailable")}</span>
                    ) : agent.auth.state === "required" ? (
                      <span className="inline-flex items-center gap-1 text-xs text-warning-foreground">
                        <LogInIcon className="size-3" />
                        {t(lacks(agent.id))}
                      </span>
                    ) : agent.auth.provider ? (
                      <span className="truncate text-xs text-muted-foreground">
                        {t("settings.via", { provider: agent.auth.provider })}
                        {agent.auth.endpoint ? <span className="font-mono text-[11px]"> · {agent.auth.endpoint}</span> : null}
                      </span>
                    ) : agent.auth.account ? (
                      <span className="text-xs text-muted-foreground">{agent.auth.account}</span>
                    ) : null}
                  </span>
                </MenuRadioItem>
              );
            })}
          </MenuRadioGroup>
        )}
        <MenuSeparator />
        <MenuItem
          disabled={loading}
          onClick={() => {
            void actions.refreshAgents().catch((error) => toast.error(errorMessage(error)));
          }}
        >
          {loading ? <Spinner className="size-3.5" /> : <RefreshCwIcon />}
          {t("settings.refreshAgents")}
        </MenuItem>
        <MenuItem onClick={() => actions.navigate({ view: "settings", section: "agents" })}>
          <SettingsIcon />
          {t("composer.manageAgents")}
        </MenuItem>
      </MenuPopup>
    </Menu>
  );
}

function WorktreePicker({
  result,
  cwd,
  home,
  onChange,
}: {
  result: WorktreesResult;
  cwd: string;
  home: string | undefined;
  onChange: (path: string) => void;
}) {
  const t = useT();
  const list = result.worktrees;
  const current = list.find((wt) => samePath(wt.path, cwd)) ?? list.find((wt) => wt.isCurrent);
  const label = (wt: WorktreeInfo) => wt.branch ?? (wt.detached && wt.head ? wt.head.slice(0, 7) : basename(wt.path));
  return (
    <Menu>
      <MenuTrigger className={cn(composerControlClass, "min-w-0 max-w-[12rem] shrink")} aria-label={t("worktree.switch")}>
        <FolderGit2Icon className="shrink-0" />
        <span className="min-w-0 truncate">{current ? label(current) : t("worktree.badge")}</span>
        {current && !current.isMain ? <span className="shrink-0 text-2xs text-muted-foreground">{t("worktree.badge")}</span> : null}
        <ChevronDownIcon className="-me-1 size-3 opacity-70" />
      </MenuTrigger>
      <MenuPopup side="top" align="start" className="w-80">
        <MenuGroupLabel>{t("worktree.switch")}</MenuGroupLabel>
        <MenuRadioGroup
          value={current?.path ?? ""}
          onValueChange={(value) => {
            const path = String(value);
            if (path && !samePath(path, cwd)) onChange(path);
          }}
        >
          {list.map((wt) => (
            <MenuRadioItem key={wt.path} value={wt.path} className="items-start py-1.5">
              <span className="flex min-w-0 flex-col">
                <span className="flex items-center gap-1.5">
                  <span className="truncate font-mono text-xs">{label(wt)}</span>
                  {wt.isMain ? <span className="shrink-0 text-2xs text-muted-foreground">{t("worktree.main")}</span> : null}
                  {wt.detached ? <span className="shrink-0 text-2xs text-muted-foreground">{t("worktree.detached")}</span> : null}
                </span>
                <span className="truncate font-mono text-[11px] text-muted-foreground" title={wt.path}>
                  {tildePath(wt.path, home)}
                </span>
              </span>
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
      </MenuPopup>
    </Menu>
  );
}

/** Local: the thread runs in `cwd`. New worktree: the first message first creates a detached
 * worktree of `cwd`'s repository at the tip of `base` (the checked-out commit when null). */
function NewWorktreePicker({
  cwd,
  enabled,
  base,
  onEnabledChange,
  onBaseChange,
}: {
  cwd: string;
  enabled: boolean;
  base: string | null;
  onEnabledChange: (enabled: boolean) => void;
  onBaseChange: (base: string) => void;
}) {
  const t = useT();
  const [branches, setBranches] = useState<GitBranchesResult | null>(null);
  const [opened, setOpened] = useState(0);
  useEffect(() => {
    setBranches(null);
  }, [cwd]);
  useEffect(() => {
    if (!enabled) return;
    let live = true;
    client()
      .request("workspace.gitBranches", { cwd })
      .then((result) => {
        if (live) setBranches(result);
      })
      .catch((error) => {
        if (live) toast.error(errorMessage(error));
      });
    return () => {
      live = false;
    };
  }, [cwd, enabled, opened]);
  const shownBase = base ?? branches?.current ?? "HEAD";
  return (
    <Menu onOpenChange={(open) => open && setOpened((count) => count + 1)}>
      <MenuTrigger className={cn(composerControlClass, "min-w-0 max-w-[14rem] shrink")} aria-label={t("worktree.runIn")}>
        {enabled ? <GitBranchPlusIcon className="shrink-0" /> : <FolderIcon className="shrink-0" />}
        <span className="min-w-0 truncate">{enabled ? t("worktree.new") : t("worktree.local")}</span>
        {enabled ? <span className="min-w-0 truncate font-mono text-2xs text-muted-foreground">{shownBase}</span> : null}
        <ChevronDownIcon className="-me-1 size-3 opacity-70" />
      </MenuTrigger>
      <MenuPopup side="top" align="start" className="w-72">
        <MenuGroupLabel>{t("worktree.runIn")}</MenuGroupLabel>
        <MenuRadioGroup value={enabled ? "new" : "local"} onValueChange={(value) => onEnabledChange(value === "new")}>
          <MenuRadioItem value="local" className="items-start py-1.5">
            <span className="flex min-w-0 flex-col">
              <span>{t("worktree.local")}</span>
              <span className="text-xs text-muted-foreground">{t("worktree.localHint")}</span>
            </span>
          </MenuRadioItem>
          <MenuRadioItem value="new" closeOnClick={false} className="items-start py-1.5">
            <span className="flex min-w-0 flex-col">
              <span>{t("worktree.new")}</span>
              <span className="text-xs text-muted-foreground">{t("worktree.newHint")}</span>
            </span>
          </MenuRadioItem>
        </MenuRadioGroup>
        {enabled ? (
          <>
            <MenuSeparator />
            <MenuGroupLabel>{t("worktree.base")}</MenuGroupLabel>
            {!branches ? (
              <div className="flex items-center gap-2 px-2.5 py-2 text-xs text-muted-foreground">
                <Spinner className="size-3.5 shrink-0" />
                <span>{t("common.loading")}</span>
              </div>
            ) : branches.branches.length === 0 ? (
              <div className="px-2.5 py-2 text-xs text-muted-foreground">{t("worktree.noBranches")}</div>
            ) : (
              <MenuRadioGroup value={base ?? branches.current ?? ""} onValueChange={(value) => onBaseChange(String(value))}>
                {branches.branches.map((branch) => (
                  <MenuRadioItem key={branch} value={branch}>
                    <span className="min-w-0 truncate font-mono text-xs">{branch}</span>
                    {branch === branches.current ? (
                      <span className="shrink-0 text-2xs text-muted-foreground">{t("worktree.current")}</span>
                    ) : null}
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
            )}
          </>
        ) : null}
      </MenuPopup>
    </Menu>
  );
}

export function SignInCard({ agent, onDone }: { agent: AgentInfo; onDone?: () => void }) {
  const t = useT();
  return (
    <div className="mx-auto mb-3 w-full max-w-(--chat-content-max-width) rounded-xl border border-warning/40 bg-warning-surface/60 px-4 py-3">
      <div className="flex items-start gap-3">
        <AgentIcon agentId={agent.id} className="mt-0.5 size-5" />
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium">{t(lacks(agent.id))}</div>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {takesServices(agent.id) ? t("agents.noModelsHint") : t("agents.signInIntro", { agent: harnessName(agent.id) ?? agent.name })}
          </p>
          <div className="mt-2.5">
            <AgentSignIn agent={agent} onDone={onDone} />
          </div>
        </div>
      </div>
    </div>
  );
}
