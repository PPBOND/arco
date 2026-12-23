import { PencilIcon, Trash2Icon, TriangleAlertIcon } from "~/components/icons";
import { type ReactNode, useEffect, useRef, useState } from "react";
import type { ModelApi } from "~/api/bindings/ModelApi";
import type { ServiceInfo } from "~/api/bindings/ServiceInfo";
import { client } from "~/api/client";
import { RpcFailure } from "~/api/protocol";
import type { AgentInfo } from "~/api/types";
import { type Translate, useT } from "~/i18n";
import { harnessName } from "~/lib/agents";
import { actions, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { Group, SubTitle } from "./settings/parts";
import { Button } from "./ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle } from "./ui/overlay";
import { Input, Label, Spinner, Textarea } from "./ui/primitives";

/** Interfaces by the names that services and the wire use. */
const INTERFACES: [ModelApi, string][] = [
  ["anthropic-messages", "Anthropic Messages"],
  ["openai-responses", "OpenAI Responses"],
  ["openai-completions", "OpenAI Chat Completions"],
];

/** What went wrong, and the core's own reason where it says more. */
function problem(error: unknown, hasKey: boolean, t: Translate): { title: string; reason?: string } {
  const reason = errorMessage(error);
  switch (error instanceof RpcFailure ? error.code : "") {
    case "auth_required": return { title: t(hasKey ? "services.keyRefused" : "services.keyNeeded") };
    case "not_found": return { title: t("services.unlisted") };
    case "agent_unavailable": return { title: t("services.noAnswer"), reason };
    case "bad_request": return { title: t("services.check"), reason };
    default: return { title: t("services.failed"), reason };
  }
}

function Field({ label, id, hint, children }: { label: string; id: string; hint?: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5">
      <Label htmlFor={id}>{label}</Label>
      {children}
      {hint ? <span className="text-xs text-muted-foreground">{hint}</span> : null}
    </div>
  );
}

/** Connects a service, or changes one. `service` can also be one that only conversations name. */
export function ServiceDialog({ agent, service, onClose }: { agent: AgentInfo; service?: ServiceInfo; onClose: () => void }) {
  const t = useT();
  const program = harnessName(agent.id) ?? agent.name;
  const connected = !!service?.baseUrl;
  const saved = useStore((s) => s.settings?.agents[agent.id]?.services?.find((entry) => entry.id === service?.id));
  const [name, setName] = useState(service?.name ?? "");
  const [address, setAddress] = useState(service?.baseUrl ?? "");
  const [key, setKey] = useState("");
  // Conversations name the interface of one model, and a gateway can have several.
  const [api, setApi] = useState<ModelApi | "">((connected && service?.api) || "");
  // One name per line, once the service turns out not to list its models.
  const [models, setModels] = useState<string | null>(null);
  const [failure, setFailure] = useState<ReturnType<typeof problem> | null>(null);
  const [busy, setBusy] = useState(false);
  const closed = useRef(false);
  useEffect(() => {
    closed.current = false;
    return () => { closed.current = true; };
  }, []);
  const names = models?.split("\n").map((line) => line.trim()).filter(Boolean);
  const ready = !!name.trim() && !!address.trim() && (!names || names.length > 0) && !busy;

  const connect = async () => {
    setBusy(true);
    setFailure(null);
    try {
      const { id } = await client().request("agents.connectService", {
        agentId: agent.id,
        id: service?.id,
        name: name.trim(),
        baseUrl: address.trim(),
        api: api || undefined,
        key: key.trim() || undefined,
        models: names,
      });
      if (!closed.current) onClose();
      // The user gave up on it before the answer came.
      else if (!connected) await client().request("agents.disconnectService", { agentId: agent.id, id });
      await actions.ensureSettings();
    } catch (error) {
      if (closed.current) return;
      if (error instanceof RpcFailure && error.code === "not_found") setModels((names) => names ?? saved?.models.map((model) => model.id).join("\n") ?? "");
      setFailure(problem(error, connected || !!key.trim(), t));
      setBusy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup className="max-w-md">
        <form
          className="flex min-h-0 flex-col gap-4 overflow-y-auto p-5"
          onSubmit={(event) => {
            event.preventDefault();
            if (ready) void connect();
          }}
        >
          <div className="flex flex-col gap-1 pe-8">
            <DialogTitle>{connected ? service.name : t("services.connectTitle")}</DialogTitle>
            <DialogDescription>{t("services.dialogHint", { agent: program })}</DialogDescription>
          </div>
          {failure ? (
            <div role="alert" className="flex gap-2 text-sm">
              <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-destructive-foreground" />
              <div className="min-w-0">
                <div className="font-medium text-destructive-foreground">{failure.title}</div>
                {failure.reason ? <p className="mt-0.5 text-xs break-words text-muted-foreground">{failure.reason}</p> : null}
              </div>
            </div>
          ) : null}
          <fieldset disabled={busy} className="contents">
            <Field label={t("custom.name")} id="service-name">
              <Input id="service-name" value={name} maxLength={40} placeholder="Magpie" autoFocus={!service} onChange={(event) => setName(event.target.value)} />
            </Field>
            <Field label={t("services.address")} id="service-address">
              <Input id="service-address" value={address} placeholder="https://gateway.example/v1" inputMode="url" autoComplete="off" spellCheck={false} autoFocus={!!service} onChange={(event) => setAddress(event.target.value)} />
            </Field>
            <Field label={t("services.key")} id="service-key" hint={t("services.keyStored", { agent: program })}>
              <Input id="service-key" type="password" value={key} placeholder={t(connected ? "services.keyKept" : "services.keyOptional")} autoComplete="new-password" onChange={(event) => setKey(event.target.value)} />
            </Field>
            {models !== null ? (
              <Field label={t("services.modelNames")} id="service-models" hint={t("services.modelNamesHint")}>
                <Textarea id="service-models" rows={3} value={models} spellCheck={false} onChange={(event) => setModels(event.target.value)} />
              </Field>
            ) : null}
            <div className="flex items-center justify-between gap-3">
              <Label htmlFor="service-api">{t("services.api")}</Label>
              <select id="service-api" className="h-8 w-52 rounded-md border bg-popover px-2 text-sm" value={api} onChange={(event) => setApi(event.target.value as ModelApi | "")}>
                <option value="">{t("services.apiAuto")}</option>
                {INTERFACES.map(([id, label]) => <option key={id} value={id}>{label}</option>)}
              </select>
            </div>
          </fieldset>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={onClose}>{t("common.cancel")}</Button>
            <Button type="submit" disabled={!ready}>{busy ? <Spinner className="size-3.5" /> : null}{t(connected ? "common.save" : "services.connect")}</Button>
          </div>
        </form>
      </DialogPopup>
    </Dialog>
  );
}

function DisconnectDialog({ agent, service, onClose }: { agent: AgentInfo; service: ServiceInfo; onClose: () => void }) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const disconnect = () => {
    setBusy(true);
    client()
      .request("agents.disconnectService", { agentId: agent.id, id: service.id })
      .then(() => actions.ensureSettings())
      .catch((error) => toast.error(errorMessage(error)))
      .finally(onClose);
  };
  return (
    <Dialog open onOpenChange={(open) => { if (!open && !busy) onClose(); }}>
      <DialogPopup className="max-w-sm">
        <div className="flex flex-col gap-4 p-5">
          <div className="flex flex-col gap-1 pe-8">
            <DialogTitle>{t("services.remove")}</DialogTitle>
            <DialogDescription>{t("services.removeConfirm", { name: service.name })}</DialogDescription>
          </div>
          <div className="flex justify-end gap-2">
            <Button variant="ghost" disabled={busy} onClick={onClose}>{t("common.cancel")}</Button>
            <Button variant="destructive" disabled={busy} onClick={disconnect}>{busy ? <Spinner className="size-3.5" /> : null}{t("services.remove")}</Button>
          </div>
        </div>
      </DialogPopup>
    </Dialog>
  );
}

/** The services of an agent on its settings page. Those that only conversations name come last. */
export function ModelServices({ agent, readOnly }: { agent: AgentInfo; readOnly: boolean }) {
  const t = useT();
  const [editing, setEditing] = useState<{ service?: ServiceInfo } | null>(null);
  const [leaving, setLeaving] = useState<ServiceInfo | null>(null);
  const services = agent.auth.services ?? [];
  if (readOnly && services.length === 0) return null;
  const line = (service: ServiceInfo) => {
    if (!service.baseUrl) return t("services.missing", { n: service.conversations });
    const address = service.baseUrl.replace(/^https:\/\//, "");
    if (service.ready || agent.auth.state === "unknown") return `${address} · ${t("services.models", { n: service.models })}`;
    return <span className="text-destructive-foreground">{`${address} · ${t("services.notReady", { agent: agent.name })}`}</span>;
  };
  return (
    <>
      <SubTitle first>{t("services.title")}</SubTitle>
      <Group>
        {services.map((service) => (
          <div key={service.id} className="flex items-center gap-4 px-4 py-3">
            <div className="min-w-0 flex-1">
              <div className="truncate text-sm font-medium">{service.name}</div>
              <div className="mt-0.5 text-xs break-words text-muted-foreground">{line(service)}</div>
            </div>
            {readOnly ? null : service.baseUrl ? (
              <div className="flex shrink-0 gap-1">
                <Button size="icon-sm" variant="ghost" aria-label={`${t("services.edit")} ${service.name}`} title={t("services.edit")} onClick={() => setEditing({ service })}><PencilIcon /></Button>
                <Button size="icon-sm" variant="ghost" aria-label={`${t("services.remove")} ${service.name}`} title={t("services.remove")} onClick={() => setLeaving(service)}><Trash2Icon /></Button>
              </div>
            ) : (
              <Button size="sm" aria-label={`${t("services.connect")} ${service.name}`} onClick={() => setEditing({ service })}>{t("services.connect")}</Button>
            )}
          </div>
        ))}
        {readOnly ? null : (
          <div className="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 px-4 py-3">
            <span className="min-w-0 flex-1 basis-44 text-xs text-muted-foreground">{t("services.hint")}</span>
            <Button size="sm" variant="outline" className="ms-auto" onClick={() => setEditing({})}>{t("services.add")}</Button>
          </div>
        )}
      </Group>
      {editing ? <ServiceDialog agent={agent} service={editing.service} onClose={() => setEditing(null)} /> : null}
      {leaving ? <DisconnectDialog agent={agent} service={leaving} onClose={() => setLeaving(null)} /> : null}
    </>
  );
}

/** Both ways to a first model, beside the composer. */
export function GetModels({ agent }: { agent: AgentInfo }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  return (
    <div className="flex flex-wrap gap-2">
      <Button size="sm" onClick={() => setOpen(true)}>{t("services.add")}</Button>
      <Button size="sm" variant="outline" onClick={() => actions.navigate({ view: "settings", section: "agents", item: agent.id })}>{t("agents.providerSignIn")}</Button>
      {/* One that does not work, or that conversations already name. */}
      {open ? <ServiceDialog agent={agent} service={agent.auth.services?.[0]} onClose={() => setOpen(false)} /> : null}
    </div>
  );
}
