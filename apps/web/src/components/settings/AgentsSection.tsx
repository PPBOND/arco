import { ChevronDownIcon, ChevronRightIcon, PlusIcon, RefreshCwIcon } from "~/components/icons";
import { type ReactNode, useEffect, useState } from "react";
import type { AccountFolder } from "~/api/bindings/AccountFolder";
import { client } from "~/api/client";
import type { AgentInfo, AgentSettings, Settings } from "~/api/types";
import { useT } from "~/i18n";
import { ACCOUNT_HARNESSES, harnessName, harnessOf, isAddedAgent, lacks, takesServices } from "~/lib/agents";
import { shortVersion } from "~/lib/format";
import { cn } from "~/lib/utils";
import { usePrefs } from "~/state/prefs";
import { actions, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { AccountPanel, accountWords } from "../AgentAccount";
import { ModelServices } from "../ModelServices";
import { limitBarTone, limitTone, shownPercent } from "../chat/RateLimits";
import { Button } from "../ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "../ui/overlay";
import { Badge, Input, Label, Spinner, Switch, Textarea } from "../ui/primitives";
import { Segmented } from "../ui/segmented";
import { AgentRateLimits } from "./AgentRateLimits";
import { CopyRow, ItemHeader, ItemRow } from "./item";
import { Group, Row, SectionTitle, SubTitle, useSettings } from "./parts";

const openAgent = (item?: string) => actions.navigate({ view: "settings", section: "agents", item });

export function AgentsSection({ item }: { item?: string }) {
  const agent = useStore((s) => s.agents.find((agent) => agent.id === item));
  const loading = useStore((s) => s.agentsLoading);
  // Removed here or on another client.
  const gone = !!item && !agent && !loading;
  useEffect(() => {
    if (gone) actions.navigate({ view: "settings", section: "agents" }, true);
  }, [gone]);
  if (item) return agent ? <AgentPage key={agent.id} agent={agent} /> : <Spinner className="mx-auto my-8 text-muted-foreground" />;
  return <AgentList />;
}

function AgentList() {
  const t = useT();
  const agents = useStore((s) => s.agents);
  const { settings } = useSettings();
  const remoteClient = useStore((s) => s.app?.remoteClient ?? false);
  const [refreshing, setRefreshing] = useState(false);
  const [adding, setAdding] = useState(false);
  const off = (agent: AgentInfo) => settings?.agents[agent.id]?.enabled === false;
  // A harness that is not here has no agent to talk to. It waits on the Harness page.
  const listed = agents
    .filter((agent) => agent.installed || isAddedAgent(agent.id))
    .sort((a, b) => Number(off(a)) - Number(off(b)));
  const addable = agents.some((agent) => agent.installed && ACCOUNT_HARNESSES.includes(agent.id));
  return (
    <section>
      <SectionTitle
        title={t("settings.agents")}
        action={remoteClient ? undefined : (
          <div className="flex items-center gap-1.5">
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label={t("settings.refreshAgents")}
              title={t("settings.refreshAgents")}
              disabled={refreshing}
              onClick={() => {
                setRefreshing(true);
                actions.refreshAgents().catch((error) => toast.error(errorMessage(error))).finally(() => setRefreshing(false));
              }}
            >
              {refreshing ? <Spinner className="size-3.5" /> : <RefreshCwIcon />}
            </Button>
            <Button size="sm" variant="outline" disabled={!addable} onClick={() => setAdding(true)}>
              <PlusIcon />
              {t("agents.add")}
            </Button>
          </div>
        )}
      />
      <p className="mb-3 text-xs text-muted-foreground">{t("agents.intro")}</p>
      <Group>
        {listed.map((agent) => <AgentRow key={agent.id} agent={agent} off={off(agent)} />)}
        {listed.length === 0 ? (
          <div className="px-4 py-7 text-center">
            <div className="text-sm font-medium">{t("agents.none")}</div>
            <p className="mt-1 text-xs text-muted-foreground">{t("agents.noneHint")}</p>
          </div>
        ) : null}
      </Group>
      {remoteClient ? <p className="mt-3 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
      {adding ? <AddAgentDialog onClose={() => setAdding(false)} /> : null}
    </section>
  );
}

export function AgentRow({ agent, off }: { agent: AgentInfo; off: boolean }) {
  const t = useT();
  const needsSignIn = !off && agent.auth.state === "required";
  const harness = harnessName(agent.id);
  let line: (string | undefined)[] = [harness && !agent.name.includes(harness) ? harness : undefined];
  if (!agent.installed) line.push(t("settings.notInstalled"));
  else if (agent.error && !off) line = [agent.error];
  else if (needsSignIn) line.push(t(lacks(agent.id)));
  else line.push(...accountWords(agent), agent.auth.provider ? t("settings.via", { provider: agent.auth.provider }) : undefined);
  const text = line.filter(Boolean).join(" · ") || shortVersion(agent.version ?? "");
  return (
    <ItemRow
      icon={agent.id}
      name={agent.name}
      pill={off ? <Badge variant="secondary">{t("settings.disabled")}</Badge> : undefined}
      line={text}
      failed={!!agent.error && !off}
      quiet={off}
      end={needsSignIn ? <Badge variant="warning">{t(takesServices(agent.id) ? "services.connect" : "native.signInTitle")}</Badge> : off ? undefined : <TightestLimit agent={agent} />}
      onOpen={() => openAgent(agent.id)}
    />
  );
}

/** The limit that ends first. */
function TightestLimit({ agent }: { agent: AgentInfo }) {
  const t = useT();
  const display = usePrefs((s) => s.usageDisplay);
  const limit = (agent.rateLimits ?? []).reduce<NonNullable<AgentInfo["rateLimits"]>[number] | null>((tightest, limit) => (!tightest || limit.usedPercent > tightest.usedPercent ? limit : tightest), null);
  if (!limit) return null;
  const percent = shownPercent(limit, display);
  return (
    <span className="hidden w-28 shrink-0 flex-col gap-1 text-[11px] leading-none tabular-nums sm:flex">
      <span className="flex justify-between gap-2">
        <span className="truncate text-muted-foreground">{limit.label}</span>
        <span className={cn("shrink-0", limitTone(limit))}>{t(display === "used" ? "usage.used" : "usage.remaining", { n: percent })}</span>
      </span>
      <span className="h-1 overflow-hidden rounded-full bg-muted">
        <span className={cn("block h-full rounded-full", limitBarTone(limit))} style={{ width: `${percent}%` }} />
      </span>
    </span>
  );
}

function AgentPage({ agent }: { agent: AgentInfo }) {
  const t = useT();
  const { settings, update } = useSettings();
  const app = useStore((s) => s.app);
  const readOnly = app?.remoteClient ?? false;
  const current = settings?.agents[agent.id];
  const [pending, setPending] = useState<boolean | null>(null);
  const [removing, setRemoving] = useState(false);
  const enabled = pending ?? current?.enabled ?? true;
  const harness = harnessName(agent.id);
  const services = takesServices(agent.id);
  const version = shortVersion(agent.version ?? "");
  const line = [harness && !agent.name.includes(harness) ? harness : "", version].filter(Boolean).join(" ");
  const created = `${(app?.dataDir ?? "").replaceAll("\\", "/")}/agents/`;
  const ownFolder = !!app && !!agent.folder?.replaceAll("\\", "/").startsWith(created);
  return (
    <section>
      <ItemHeader
        back={t("settings.agents")}
        onBack={() => openAgent()}
        icon={agent.id}
        name={agent.name}
        line={line}
        action={(
          <Switch
            checked={enabled}
            disabled={readOnly || pending !== null}
            aria-label={t("settings.enabled")}
            onCheckedChange={(next) => {
              setPending(next);
              void update({ agents: { [agent.id]: { enabled: next } } }).finally(() => setPending(null));
            }}
          />
        )}
      />
      {agent.error && enabled ? <Group className="mb-4"><p className="px-4 py-3 text-xs break-words whitespace-pre-wrap text-destructive-foreground">{agent.error}</p></Group> : null}
      {readOnly ? <p className="mb-3 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
      {enabled && agent.installed ? (
        <>
          {services ? <ModelServices agent={agent} readOnly={readOnly} /> : null}
          <SubTitle first={!services}>{t(services ? "agents.providers" : "agents.account")}</SubTitle>
          <Group><AccountPanel agent={agent} readOnly={readOnly} ownFolder={ownFolder} /></Group>
          {agent.rateLimits?.length ? (
            <>
              <SubTitle>{t("usage.limits")}</SubTitle>
              <Group><AgentRateLimits agent={agent} /></Group>
            </>
          ) : null}
        </>
      ) : null}
      <SubTitle>{t("agents.setup")}</SubTitle>
      <Group>
        {readOnly ? null : <NameRow agent={agent} onSave={update} />}
        <button
          type="button"
          onClick={() => actions.navigate({ view: "settings", section: "harnesses", item: harnessOf(agent.id) })}
          className="flex min-h-11 w-full cursor-pointer items-center gap-2 px-4 py-2 text-left hover:bg-accent/50"
        >
          <span className="text-sm font-medium">{t("harness.title")}</span>
          <span className="ms-auto min-w-0 truncate text-xs text-muted-foreground">{harness ?? agent.name} {version}</span>
          <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground/70" />
        </button>
        {agent.folder ? <CopyRow path label={t("agents.folder")} text={agent.folder} hint={t("agents.folderHint")} /> : null}
        {readOnly ? null : <LaunchForm agent={agent} settings={current} onSave={update} />}
      </Group>
      {isAddedAgent(agent.id) && !readOnly ? (
        <Group className="mt-4">
          <Row label={t("agents.remove")} hint={t("agents.removeHint")}>
            <Button size="sm" variant="destructive-outline" onClick={() => setRemoving(true)}>{t("composer.removeAttachment")}</Button>
          </Row>
        </Group>
      ) : null}
      {removing ? <RemoveAgentDialog agent={agent} ownFolder={ownFolder} onClose={() => setRemoving(false)} /> : null}
    </section>
  );
}

function NameRow({ agent, onSave }: { agent: AgentInfo; onSave: (patch: unknown) => Promise<Settings | null> }) {
  const t = useT();
  const [name, setName] = useState(agent.name);
  useEffect(() => setName(agent.name), [agent.name]);
  const changed = name.trim() !== agent.name;
  return (
    <form
      className="flex items-center justify-between gap-6 px-4 py-2.5"
      onSubmit={(event) => {
        event.preventDefault();
        // Without a name of its own the agent has its harness's again.
        if (changed) void onSave({ agents: { [agent.id]: { name: name.trim() || null } } });
      }}
    >
      <label htmlFor="agent-page-name" className="shrink-0 text-sm font-medium">{t("custom.name")}</label>
      <span className="flex min-w-0 items-center gap-2">
        <Input id="agent-page-name" value={name} maxLength={40} className="w-48" onChange={(event) => setName(event.target.value)} />
        {changed ? <Button type="submit" size="sm">{t("common.save")}</Button> : null}
      </span>
    </form>
  );
}

const FOLDER_VARIABLES: Record<string, string> = { claude: "CLAUDE_CONFIG_DIR", codex: "CODEX_HOME", antigravity: "ANTIGRAVITY_GEMINI_DIR" };

/** Variables that belong to another control: the folder of an added agent. */
function ownVariable(agentId: string, variable: string) {
  return isAddedAgent(agentId) && variable.toUpperCase() === FOLDER_VARIABLES[harnessOf(agentId)];
}

/** The arguments and variables an agent is started with. The program is its harness's. */
function LaunchForm({ agent, settings, onSave }: { agent: AgentInfo; settings: AgentSettings | undefined; onSave: (patch: unknown) => Promise<Settings | null> }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const saved = {
    program: settings?.binaryPath ?? "",
    args: (settings?.extraArgs ?? []).join("\n"),
    env: Object.entries(settings?.env ?? {}).filter(([key]) => !ownVariable(agent.id, key)).map(([key, value]) => `${key}=${value}`).join("\n"),
  };
  const [draft, setDraft] = useState(saved);
  useEffect(() => setDraft(saved), [settings]);
  const added = isAddedAgent(agent.id);
  const save = () => {
    const env: Record<string, string | null> = {};
    for (const key of Object.keys(settings?.env ?? {})) if (!ownVariable(agent.id, key)) env[key] = null;
    for (const line of draft.env.split("\n")) {
      const index = line.indexOf("=");
      if (index > 0) env[line.slice(0, index).trim()] = line.slice(index + 1);
    }
    void onSave({
      agents: {
        [agent.id]: {
          extraArgs: draft.args.split("\n").map((arg) => arg.trim()).filter(Boolean),
          env,
          ...(added ? { binaryPath: draft.program.trim() || null } : {}),
        },
      },
    });
  };
  const field = (label: string, hint: string, input: ReactNode) => (
    <div className="flex flex-col gap-1.5">
      <Label>{label}</Label>
      {input}
      <span className="text-xs text-muted-foreground">{hint}</span>
    </div>
  );
  return (
    <div>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex w-full cursor-pointer items-center gap-2 px-4 py-2.5 text-left text-sm font-medium hover:bg-accent/50">
        <ChevronDownIcon className={cn("size-3.5 text-muted-foreground transition-transform", !open && "-rotate-90")} />
        {t("agents.launch")}
      </button>
      {open ? (
        <div className="flex flex-col gap-3 px-4 pt-1 pb-4">
          {added ? field(t("settings.binaryOverride"), t("settings.binaryOverrideHint"), (
            <Input value={draft.program} placeholder={agent.path ?? ""} className="font-mono text-xs sm:text-xs" onChange={(event) => setDraft({ ...draft, program: event.target.value })} />
          )) : null}
          <div className="grid gap-3 sm:grid-cols-2">
            {field(t("settings.extraArgs"), t("settings.extraArgsHint"), <Textarea rows={3} value={draft.args} onChange={(event) => setDraft({ ...draft, args: event.target.value })} />)}
            {field(t("settings.env"), t("settings.envHint"), <Textarea rows={3} value={draft.env} onChange={(event) => setDraft({ ...draft, env: event.target.value })} />)}
          </div>
          <div className="flex justify-end"><Button size="sm" onClick={save}>{t("common.save")}</Button></div>
        </div>
      ) : null}
    </div>
  );
}

function RemoveAgentDialog({ agent, ownFolder, onClose }: { agent: AgentInfo; ownFolder: boolean; onClose: () => void }) {
  const t = useT();
  const canSignOut = !!agent.auth.canSignOut;
  // Another program can use a folder that Arco did not create.
  const [signOut, setSignOut] = useState(canSignOut && ownFolder);
  const [busy, setBusy] = useState(false);
  const remove = () => {
    setBusy(true);
    client()
      .request("agents.remove", { agentId: agent.id, signOut })
      .then(async () => {
        onClose();
        openAgent();
        await actions.ensureSettings();
      })
      .catch((error) => toast.error(errorMessage(error)))
      .finally(() => setBusy(false));
  };
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogPopup className="max-w-md">
        <div className="flex flex-col gap-4 p-5">
          <div className="flex flex-col gap-1 pe-8">
            <DialogTitle>{t("agents.removeConfirm", { agent: agent.name })}</DialogTitle>
            <DialogDescription>{t("agents.removeHint")}</DialogDescription>
          </div>
          {canSignOut ? (
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" checked={signOut} disabled={busy} onChange={(event) => setSignOut(event.target.checked)} />
              {t("agents.removeSignOut")}
            </label>
          ) : null}
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
            <Button variant="destructive" disabled={busy} onClick={remove}>{busy ? <Spinner className="size-3.5" /> : null}{t("composer.removeAttachment")}</Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

export function AddAgentDialog({ harness: wanted, onClose }: { harness?: string; onClose: () => void }) {
  const t = useT();
  const agents = useStore((s) => s.agents);
  const addable = agents.filter((agent) => agent.installed && ACCOUNT_HARNESSES.includes(agent.id)).map((agent) => agent.id);
  const [harness, setHarness] = useState(wanted ?? addable[0] ?? "codex");
  const [name, setName] = useState("");
  const [folder, setFolder] = useState<string | null>(null);
  const [folders, setFolders] = useState<AccountFolder[]>([]);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    client().request("agents.accountFolders", {}).then(({ folders }) => setFolders(folders)).catch((error) => toast.error(errorMessage(error)));
  }, []);
  const add = () => {
    setBusy(true);
    client()
      .request("agents.add", { harness, name: name.trim() || undefined, folder: folder ?? undefined })
      .then(async ({ agentId }) => {
        await Promise.all([actions.loadAgents(), actions.ensureSettings()]);
        onClose();
        openAgent(agentId);
      })
      .catch((error) => toast.error(errorMessage(error)))
      .finally(() => setBusy(false));
  };
  const choices = [{ folder: null, name: t("agents.folderNew"), hint: t("agents.folderNewHint") }, ...folders.filter((entry) => entry.harness === harness).map((entry) => ({ folder: entry.folder, name: entry.name, hint: entry.folder }))];
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogPopup className="max-w-md">
        <form
          className="flex min-h-0 flex-col gap-4 overflow-y-auto p-5"
          onSubmit={(event) => {
            event.preventDefault();
            add();
          }}
        >
          <div className="flex flex-col gap-1 pe-8">
            <DialogTitle>{t("agents.add")}</DialogTitle>
            <DialogDescription>{t("agents.addHint")}</DialogDescription>
          </div>
          {addable.length > 1 ? (
            <div className="flex flex-col gap-1.5">
              <Label>{t("harness.title")}</Label>
              <Segmented
                label={t("harness.title")}
                className="self-start"
                value={harness}
                options={addable.map((id) => ({ value: id, label: harnessName(id) ?? id }))}
                onChange={(next) => {
                  setHarness(next);
                  setFolder(null);
                }}
              />
            </div>
          ) : null}
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="agent-name">{t("custom.name")}</Label>
            <Input id="agent-name" value={name} maxLength={40} placeholder={t("agents.addNameHint")} onChange={(event) => setName(event.target.value)} />
          </div>
          <div className="flex flex-col gap-1.5" role="radiogroup" aria-label={t("agents.folder")}>
            <Label>{t("agents.folder")}</Label>
            {choices.map((choice) => (
              <label key={choice.folder ?? ""} className={cn("flex cursor-pointer items-center gap-3 rounded-lg border px-3 py-2 hover:border-foreground/25", folder === choice.folder && "border-primary bg-primary/6 hover:border-primary")}>
                <input type="radio" name="agent-folder" className="sr-only" checked={folder === choice.folder} onChange={() => setFolder(choice.folder)} />
                <span className="min-w-0">
                  <span className="block truncate text-sm font-medium">{choice.name}</span>
                  <span className="block truncate text-xs text-muted-foreground" title={choice.hint}>{choice.hint}</span>
                </span>
              </label>
            ))}
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
            <Button type="submit" disabled={busy}>{busy ? <Spinner className="size-3.5" /> : null}{t("composer.add")}</Button>
          </div>
        </form>
      </DialogPopup>
    </Dialog>
  );
}
