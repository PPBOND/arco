import { ExternalLinkIcon, PlusIcon, RefreshCwIcon, TriangleAlertIcon } from "~/components/icons";
import { useCallback, useEffect, useState } from "react";
import type { HarnessAction } from "~/api/bindings/HarnessAction";
import type { HarnessInfo } from "~/api/bindings/HarnessInfo";
import type { HarnessTask } from "~/api/bindings/HarnessTask";
import { client } from "~/api/client";
import { type Translate, useT } from "~/i18n";
import { ACCOUNT_HARNESSES, harnessOf } from "~/lib/agents";
import { relativeTime } from "~/lib/format";
import { actions, useIsLocalDesktop, useReadOnlyHost, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { useNow } from "../hooks";
import { Button } from "../ui/button";
import { Badge, Input, Spinner } from "../ui/primitives";
import { AddAgentDialog, AgentRow } from "./AgentsSection";
import { BUILTIN_AGENT_IDS, CustomAgents } from "./CustomAgents";
import { CopyRow, ItemHeader, ItemRow } from "./item";
import { Group, SectionTitle, SubTitle, useSettings } from "./parts";

/** Opening the page asks the makers again when their last answer is older than this. */
const STALE_MS = 6 * 60 * 60 * 1000;
let asked = false;

const openHarness = (item?: string) => actions.navigate({ view: "settings", section: "harnesses", item });
const checkedAt = (harnesses: HarnessInfo[]) => Math.max(0, ...harnesses.map((harness) => harness.checkedAt ?? 0));

function sourceText(harness: HarnessInfo, t: Translate) {
  if (!harness.source) return undefined;
  const manager = { npm: "npm", winget: "winget", brew: "Homebrew" }[harness.source];
  return manager ? t("harness.via", { manager }) : t("harness.standalone");
}

const failedTitle = (action: HarnessAction) => (action === "install" ? "harness.installFailed" : "harness.updateFailed");
const runningText = (action: HarnessAction) => (action === "install" ? "harness.installing" : "harness.updating");

function run(harness: string, action: HarnessAction) {
  client().request("harnesses.run", { harness, action }).catch((error) => toast.error(errorMessage(error)));
}

function canRun(harness: HarnessInfo) {
  return !!(harness.command || (harness.managedUpdate && harness.path && harness.outdated));
}

function runVersion(harness: HarnessInfo, action: HarnessAction, t: Translate) {
  if (action !== "update" || !harness.managedUpdate) return run(harness.id, action);
  if (!harness.path || !harness.latest || !window.confirm(t("harness.switchMagpie", { version: harness.latest }) + "\n\n" + harness.path)) return;
  client().request("harnesses.run", { harness: harness.id, action, replaceProgram: harness.path })
    .catch((error) => toast.error(errorMessage(error)));
}

/** The harnesses, and asking their makers for newer versions. */
function useHarnesses() {
  const harnesses = useStore((s) => s.harnesses);
  const readOnly = useReadOnlyHost();
  const connected = useStore((s) => s.connection === "open");
  const [checking, setChecking] = useState(false);
  const [failed, setFailed] = useState<string | null>(null);
  const check = useCallback(() => {
    setChecking(true);
    setFailed(null);
    client()
      .request("harnesses.list", { check: true })
      .then(({ harnesses }) => useStore.setState({ harnesses }))
      .catch((error) => setFailed(errorMessage(error)))
      .finally(() => setChecking(false));
  }, []);
  useEffect(() => {
    if (!connected) return;
    client()
      .request("harnesses.list", {})
      .then(({ harnesses }) => {
        useStore.setState({ harnesses });
        if (asked || readOnly || Date.now() - checkedAt(harnesses) < STALE_MS) return;
        asked = true;
        check();
      })
      .catch((error) => toast.error(errorMessage(error)));
  }, [connected, readOnly, check]);
  return { harnesses, readOnly, checking, failed, check };
}

export function HarnessSection({ item }: { item?: string }) {
  const { harnesses, readOnly, checking, failed, check } = useHarnesses();
  const harness = harnesses.find((harness) => harness.id === item);
  const gone = !!item && !harness && harnesses.length > 0;
  useEffect(() => {
    if (gone) actions.navigate({ view: "settings", section: "harnesses" }, true);
  }, [gone]);
  if (item) return harness ? <HarnessPage key={harness.id} harness={harness} readOnly={readOnly} /> : <Spinner className="mx-auto my-8 text-muted-foreground" />;
  return <HarnessList harnesses={harnesses} readOnly={readOnly} checking={checking} failed={failed} onCheck={check} />;
}

function HarnessList({ harnesses, readOnly, checking, failed, onCheck }: { harnesses: HarnessInfo[]; readOnly: boolean; checking: boolean; failed: string | null; onCheck: () => void }) {
  const t = useT();
  const now = useNow(60_000);
  const agents = useStore((s) => s.agents);
  const { settings, update } = useSettings();
  const at = checkedAt(harnesses);
  const known = harnesses.filter((harness) => !harness.custom);
  const groups = [
    ["harness.installed", known.filter((harness) => harness.installed)],
    ["harness.available", known.filter((harness) => !harness.installed)],
  ] as const;
  const custom = new Set(settings?.customAcpAgents.map((agent) => agent.id));
  const reserved = [...BUILTIN_AGENT_IDS, ...agents.map((agent) => agent.id).filter((id) => !custom.has(id))];
  return (
    <section>
      <SectionTitle
        title={t("harness.title")}
        action={readOnly ? undefined : (
          <div className="flex items-center gap-2.5 text-xs text-muted-foreground">
            {checking ? null : failed ? <span className="text-destructive-foreground" title={failed}>{t("harness.updateFailed")}</span> : at ? <span>{t("harness.checked", { time: now - at < 60_000 ? t("time.minutes", { n: 1 }) : relativeTime(at, t, now) })}</span> : null}
            <Button size="sm" variant="outline" disabled={checking} onClick={onCheck}>
              {checking ? <Spinner className="size-3.5" /> : <RefreshCwIcon />}
              {t("harness.check")}
            </Button>
          </div>
        )}
      />
      <p className="mb-3 text-xs text-muted-foreground">{t("harness.intro")}</p>
      {groups.map(([title, shown], index) => shown.length > 0 ? (
        <div key={title}>
          <SubTitle first={index === 0}>{t(title)}</SubTitle>
          <Group>{shown.map((harness) => <HarnessRow key={harness.id} harness={harness} readOnly={readOnly} />)}</Group>
        </div>
      ) : null)}
      <CustomAgents settings={settings} readOnly={readOnly} reservedIds={reserved} onSave={update} />
    </section>
  );
}

function HarnessRow({ harness, readOnly }: { harness: HarnessInfo; readOnly: boolean }) {
  const t = useT();
  const { task } = harness;
  const running = !!task && !task.error;
  const action: HarnessAction | null = harness.removed ? "restore" : !harness.installed ? "install" : harness.outdated ? "update" : null;
  const line = task
    ? [t(task.error ? failedTitle(task.action) : runningText(task.action)), task.error ? undefined : task.output]
    : harness.installed
      ? [harness.version, sourceText(harness, t), harness.agents.length > 1 ? t("harness.agentCount", { n: harness.agents.length }) : undefined]
      : [harness.vendor];
  const button = action && (canRun(harness) || harness.removed) && !task && !readOnly;
  const label = t(harness.removed ? "settings.enabled" : action === "install" ? "harness.install" : "harness.update");
  const newer = harness.outdated ? t("harness.newer", { version: harness.latest ?? "" }) : null;
  return (
    <ItemRow
      icon={harness.id}
      name={harness.name}
      lead={newer && button ? <span className="text-warning-foreground sm:hidden">{newer} · </span> : undefined}
      line={line.filter(Boolean).join(" · ")}
      failed={!!task?.error}
      end={running ? <Spinner className="size-3.5" />
        : newer ? <Badge variant="warning" className={button ? "hidden sm:inline-flex" : undefined}>{newer}</Badge>
          : harness.installed && harness.latest && harness.version ? <span className="shrink-0 text-xs text-muted-foreground">{t("harness.current")}</span> : undefined}
      button={button ? (
        <Button size="sm" variant="outline" aria-label={`${label} ${harness.name}`} onClick={() => runVersion(harness, action, t)}>
          {label}
        </Button>
      ) : undefined}
      onOpen={() => openHarness(harness.id)}
    />
  );
}

function TaskRow({ harness, task, readOnly }: { harness: HarnessInfo; task: HarnessTask; readOnly: boolean }) {
  const t = useT();
  const local = useIsLocalDesktop();
  const end = () => void client().request("harnesses.cancel", { harness: harness.id }).catch((error) => toast.error(errorMessage(error)));
  return (
    <div className="flex items-start gap-2.5 px-4 py-3">
      {task.error ? <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-destructive-foreground" /> : <Spinner className="mt-0.5 size-4 shrink-0 text-primary" />}
      <div className="min-w-0 flex-1">
        <div className={task.error ? "text-sm font-medium text-destructive-foreground" : "text-sm font-medium"}>{t(task.error ? failedTitle(task.action) : runningText(task.action))}</div>
        <p className="mt-0.5 text-xs break-words whitespace-pre-wrap text-muted-foreground">
          {task.error ?? task.output ?? (task.action === "install" ? t(local ? "harness.inTerminal" : "harness.inTerminalThere") : harness.command)}
        </p>
      </div>
      {readOnly ? null : <Button size="sm" variant="ghost" onClick={end}>{t(task.error ? "common.close" : "common.cancel")}</Button>}
    </div>
  );
}

function HarnessPage({ harness, readOnly }: { harness: HarnessInfo; readOnly: boolean }) {
  const t = useT();
  const agents = useStore((s) => s.agents);
  const { settings } = useSettings();
  const [adding, setAdding] = useState(false);
  const { task } = harness;
  const users = agents.filter((agent) => harnessOf(agent.id) === harness.id && (harness.installed || agent.id !== harness.id));
  const action: HarnessAction = harness.installed ? "update" : "install";
  const wanted = !harness.installed || harness.outdated || !harness.latest || !harness.version;
  return (
    <section>
      <ItemHeader
        back={t("harness.title")}
        onBack={() => openHarness()}
        icon={harness.id}
        name={harness.name}
        line={[harness.vendor, sourceText(harness, t)].filter(Boolean).join(" · ")}
        action={harness.website ? (
          <Button size="sm" variant="outline" render={<a href={harness.website} target="_blank" rel="noreferrer noopener" />}>
            <ExternalLinkIcon />
            {t("harness.website")}
          </Button>
        ) : undefined}
      />
      {readOnly ? <p className="mb-3 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
      <SubTitle first>{t("settings.version")}</SubTitle>
      <Group>
        {task ? <TaskRow harness={harness} task={task} readOnly={readOnly} /> : null}
        {task && !task.error ? null : (
          <div className="flex items-center gap-4 px-4 py-3">
            <div className="min-w-0 flex-1">
              <div className="truncate text-sm font-medium tabular-nums">{harness.installed ? harness.version ?? t("harness.unknown") : t("harness.notInstalled")}</div>
              {harness.installed && harness.latest && harness.version ? <div className="text-xs text-muted-foreground">{harness.outdated ? t("harness.newer", { version: harness.latest }) : t("harness.current")}</div> : null}
            </div>
            {harness.removed && !readOnly ? <Button size="sm" onClick={() => run(harness.id, "restore")}>{t("settings.enabled")}</Button> : canRun(harness) && wanted && !readOnly ? (
              <Button size="sm" variant={harness.outdated || !harness.installed ? "default" : "outline"} onClick={() => runVersion(harness, action, t)}>
                {t(action === "install" ? "harness.install" : "harness.update")}
              </Button>
            ) : null}
          </div>
        )}
        {task && !task.error ? null : harness.command && wanted && !readOnly ? (
          <CopyRow text={harness.command} hint={t(harness.installed ? "harness.commandHint" : "harness.installHint")} />
        ) : harness.outdated && !canRun(harness) ? (
          <p className="px-4 py-3 text-xs text-muted-foreground">{t("harness.manual")}</p>
        ) : null}
      </Group>
      {harness.installed && harness.path && !harness.custom ? (
        <>
          <SubTitle>{t("harness.program")}</SubTitle>
          <Group>
            <CopyRow path text={harness.path} hint={t("harness.programHint")} />
            {readOnly ? null : <ProgramForm harness={harness} />}
            {readOnly || task ? null : <div className="flex justify-end p-3">
              <Button size="sm" variant="outline" onClick={() => {
                const title = t(harness.uninstallCommand ? "voice.uninstall" : "sidebar.remove");
                if (window.confirm(`${title} ${harness.name}?\n${harness.uninstallCommand ?? harness.path}`)) {
                  run(harness.id, harness.uninstallCommand ? "uninstall" : "remove");
                }
              }}>{t(harness.uninstallCommand ? "voice.uninstall" : "sidebar.remove")}</Button>
            </div>}
          </Group>
        </>
      ) : null}
      {users.length > 0 ? (
        <>
          <div className="mt-6 mb-2 flex items-center justify-between">
            <h3 className="text-sm font-medium text-muted-foreground">{t("settings.agents")}</h3>
            {ACCOUNT_HARNESSES.includes(harness.id) && harness.installed && !readOnly ? (
              <Button size="xs" variant="ghost" onClick={() => setAdding(true)}><PlusIcon />{t("agents.add")}</Button>
            ) : null}
          </div>
          <Group>{users.map((agent) => <AgentRow key={agent.id} agent={agent} off={settings?.agents[agent.id]?.enabled === false} />)}</Group>
        </>
      ) : null}
      {adding ? <AddAgentDialog harness={harness.id} onClose={() => setAdding(false)} /> : null}
    </section>
  );
}

/** Another program for this harness, by its path. A browser cannot pick a file on the computer. */
function ProgramForm({ harness }: { harness: HarnessInfo }) {
  const t = useT();
  const { settings, update } = useSettings();
  const saved = settings?.agents[harness.id]?.binaryPath ?? "";
  const [program, setProgram] = useState(saved);
  useEffect(() => setProgram(saved), [saved]);
  const save = (binaryPath: string | null) => void update({ agents: { [harness.id]: { binaryPath } } });
  return (
    <form
      className="flex flex-wrap gap-2 px-4 py-3"
      onSubmit={(event) => {
        event.preventDefault();
        save(program.trim() || null);
      }}
    >
      <Input value={program} aria-label={t("settings.binaryOverride")} placeholder={t("settings.binaryOverride")} className="min-w-48 flex-1 font-mono text-xs sm:text-xs" onChange={(event) => setProgram(event.target.value)} />
      {program.trim() !== saved ? <Button type="submit" size="sm" className="self-center">{t("common.save")}</Button> : null}
      {saved ? <Button size="sm" variant="ghost" className="self-center" onClick={() => save(null)}>{t("harness.detect")}</Button> : null}
    </form>
  );
}
