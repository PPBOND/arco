import { CheckIcon, ChevronDownIcon, ChevronRightIcon, CopyIcon, ExternalLinkIcon, RefreshCwIcon, SquareTerminalIcon, TriangleAlertIcon } from "~/components/icons";
import { type ReactNode, useEffect, useState } from "react";
import { client } from "~/api/client";
import type { AuthMethod } from "~/api/bindings/AuthMethod";
import type { SignIn } from "~/api/bindings/SignIn";
import type { AgentInfo } from "~/api/types";
import { type Translate, useT } from "~/i18n";
import { harnessName, harnessOf, takesServices } from "~/lib/agents";
import { cn, copyText } from "~/lib/utils";
import { useReadOnlyHost, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { GetModels } from "./ModelServices";
import { Button } from "./ui/button";
import { Dialog, DialogDescription, DialogPopup, DialogTitle, Menu, MenuItem, MenuPopup, MenuTrigger } from "./ui/overlay";
import { Badge, Input, Spinner } from "./ui/primitives";

/** The name of a method in the user's language. Other agents name theirs themselves. */
function methodName(agentId: string, method: AuthMethod, t: Translate) {
  const known = { codex: ["chatgpt", "chatgptDeviceCode"], claude: ["claudeai", "console"] }[harnessOf(agentId)];
  if (!known?.includes(method.id)) return method.name;
  return t(`signin.${method.id}` as "signin.chatgpt" | "signin.chatgptDeviceCode" | "signin.claudeai" | "signin.console");
}

/** The ways to sign in that work from this browser. Codex's own page sends the browser back to a port of
 *  the computer that Codex runs on, so from another one only its code gets through. */
function useWays({ id, auth: { methods } }: AgentInfo) {
  const remote = useStore((s) => !!s.app?.remoteClient);
  const byCode = (method: AuthMethod) => method.id === "chatgptDeviceCode";
  return remote && harnessOf(id) === "codex" && methods.some(byCode) ? methods.filter(byCode) : methods;
}

/** Who is signed in and on which plan, as far as the agent says. */
export function accountWords(agent: AgentInfo) {
  return [agent.auth.email, agent.auth.account].filter((text): text is string => !!text);
}

/** Starts, continues and ends an agent's own sign-in. The core tells how it goes on. */
function useSignIn(agent: AgentInfo) {
  const [starting, setStarting] = useState(false);
  const signIn = useStore((s) => s.signIns[agent.id]) ?? null;
  const agentId = agent.id;
  const fail = (error: unknown) => {
    const failed: SignIn = { agentId, methodId: "", url: null, code: null, takesCode: false, terminal: false, error: errorMessage(error) };
    useStore.setState((s) => ({ signIns: { ...s.signIns, [agentId]: failed } }));
  };
  const forget = () => useStore.setState((s) => ({ signIns: Object.fromEntries(Object.entries(s.signIns).filter(([id]) => id !== agentId)) }));
  return {
    signIn,
    starting: starting && !signIn,
    start: (methodId: string) => {
      setStarting(true);
      forget();
      client()
        .request("agents.authenticate", { agentId, methodId })
        // A browser blocks a page that is not opened by a click. The panel then offers its link.
        .then(({ url }) => { if (url) window.open(url, "_blank", "noopener,noreferrer"); })
        .catch(fail)
        .finally(() => setStarting(false));
    },
    cancel: () => {
      forget();
      void client().request("agents.cancelSignIn", { agentId }).catch((error) => toast.error(errorMessage(error)));
    },
    send: (code: string) => client().request("agents.sendSignInCode", { agentId, code }).catch((error) => toast.error(errorMessage(error))),
  };
}

function CopyButton({ text, label, children }: { text: string; label: string; children?: ReactNode }) {
  const [copied, setCopied] = useState(false);
  return (
    <Button
      size={children ? "sm" : "icon-sm"}
      variant="ghost"
      aria-label={label}
      onClick={() => void copyText(text).then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })}
    >
      {copied ? <CheckIcon /> : children ? null : <CopyIcon />}
      {children}
    </Button>
  );
}

function UnderWay({ agentId, signIn, onCancel, onCode }: { agentId: string; signIn: SignIn | null; onCancel: () => void; onCode: (code: string) => void }) {
  const t = useT();
  const [code, setCode] = useState("");
  const remote = useStore((s) => !!s.app?.remoteClient);
  // Other agents open their page themselves and say nothing about it.
  const silent = !["codex", "claude", "pi"].includes(harnessOf(agentId));
  const text = !signIn ? (remote && silent ? "signin.openedThere" : "composer.signingIn")
    : signIn.terminal ? (remote ? "signin.inTerminalThere" : "signin.inTerminal")
      : signIn.code ? "signin.enterCode" : "signin.inBrowser";
  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex min-h-7 items-center gap-2.5">
        <Spinner className="size-4 shrink-0 text-primary" />
        <span className="min-w-0 flex-1 text-sm font-medium">{t(text)}</span>
        <Button size="sm" variant="ghost" disabled={!signIn} onClick={onCancel}>{t("common.cancel")}</Button>
      </div>
      {signIn?.code ? (
        <div className="flex items-center gap-2">
          <span className="font-mono text-2xl font-semibold tracking-wider select-all">{signIn.code}</span>
          <CopyButton text={signIn.code} label={t("common.copy")} />
        </div>
      ) : null}
      {signIn?.url ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" variant="outline" render={<a href={signIn.url} target="_blank" rel="noreferrer noopener" />}>
            <ExternalLinkIcon />
            {t("signin.openAgain")}
          </Button>
          <CopyButton text={signIn.url} label={t("open.copyLink")}>{t("open.copyLink")}</CopyButton>
        </div>
      ) : null}
      {signIn?.takesCode ? (
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (!code.trim()) return;
            onCode(code.trim());
            setCode("");
          }}
        >
          <Input value={code} aria-label={t("signin.pasteCode")} placeholder={t("signin.pasteCode")} autoComplete="off" onChange={(event) => setCode(event.target.value)} />
          <Button type="submit" disabled={!code.trim()}>{t("signin.submit")}</Button>
        </form>
      ) : null}
    </div>
  );
}

function Failure({ reason }: { reason: string }) {
  const t = useT();
  return (
    <div className="flex gap-2 text-sm">
      <TriangleAlertIcon className="mt-0.5 size-4 shrink-0 text-destructive-foreground" />
      <div className="min-w-0">
        <div className="font-medium text-destructive-foreground">{t("signin.failed")}</div>
        <p className="mt-0.5 text-xs break-words whitespace-pre-wrap text-muted-foreground">{reason}</p>
      </div>
    </div>
  );
}

/** The agents of a computer with an older Arco are signed in there. This looks whether that has happened. */
function SignInElsewhere({ onDone, agentId }: { agentId: string; onDone?: () => void }) {
  const t = useT();
  const [checking, setChecking] = useState(false);
  return (
    <div className="flex min-w-0 flex-col items-start gap-2">
      <p className="text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p>
      <Button
        size="sm"
        variant="outline"
        disabled={checking}
        onClick={() => {
          setChecking(true);
          client()
            .request("agents.refresh", {})
            .then(({ agents }) => {
              useStore.setState({ agents });
              if (agents.find((agent) => agent.id === agentId)?.auth.state === "ok") onDone?.();
            })
            .catch((error) => toast.error(errorMessage(error)))
            .finally(() => setChecking(false));
        }}
      >
        {checking ? <Spinner className="size-3.5" /> : <RefreshCwIcon />}
        {t("signin.check")}
      </Button>
    </div>
  );
}

/** The sign-in beside the composer, for an agent that needs one. */
export function AgentSignIn({ agent, onDone }: { agent: AgentInfo; onDone?: () => void }) {
  const t = useT();
  const readOnly = useReadOnlyHost();
  const ways = useWays(agent);
  const { signIn, starting, start, cancel, send } = useSignIn(agent);
  const signedIn = agent.auth.state === "ok";
  useEffect(() => {
    if (signedIn) onDone?.();
  }, [signedIn, onDone]);
  if (readOnly) return <SignInElsewhere agentId={agent.id} onDone={onDone} />;
  if (starting || (signIn && !signIn.error)) return <UnderWay agentId={agent.id} signIn={signIn} onCancel={cancel} onCode={send} />;
  if (takesServices(agent.id)) return <GetModels agent={agent} />;
  return (
    <div className="flex flex-col gap-2.5">
      {signIn?.error ? <Failure reason={signIn.error} /> : null}
      <div className="flex flex-wrap gap-2">
        {ways.slice(0, 4).map((method, index) => (
          <Button key={method.id} size="sm" variant={index === 0 ? "default" : "outline"} title={method.description ?? undefined} onClick={() => start(method.id)}>
            {methodName(agent.id, method, t)}
          </Button>
        ))}
      </div>
    </div>
  );
}

function MethodIcon({ method }: { method: AuthMethod }) {
  return method.terminal ? <SquareTerminalIcon className="size-4 shrink-0 text-primary" /> : <ExternalLinkIcon className="size-4 shrink-0 text-primary" />;
}

/** An agent's account on its settings page: who is signed in, and every way to change that. */
export function AccountPanel({ agent, readOnly, ownFolder }: { agent: AgentInfo; readOnly: boolean; ownFolder: boolean }) {
  const t = useT();
  const { signIn, starting, start, cancel, send } = useSignIn(agent);
  const [leaving, setLeaving] = useState<{ methodId: string | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const { state, provider, endpoint } = agent.auth;
  const methods = useWays(agent);
  const words = accountWords(agent);
  const several = methods.some((method) => method.signedIn !== undefined);

  const signOut = () => {
    setBusy(true);
    client()
      .request("agents.signOut", { agentId: agent.id, methodId: leaving?.methodId ?? undefined })
      .then(({ message }) => { if (message) toast.info(message); })
      .catch((error) => toast.error(errorMessage(error)))
      .finally(() => {
        setBusy(false);
        setLeaving(null);
      });
  };

  if (!readOnly && (starting || (signIn && !signIn.error))) {
    return <div className="px-4 py-3.5"><UnderWay agentId={agent.id} signIn={signIn} onCancel={cancel} onCode={send} /></div>;
  }
  const title = words[0] ?? (state === "ok" ? t("settings.authOk") : state === "required" ? t(takesServices(agent.id) ? "agents.noModels" : "settings.authRequired") : t("agents.accountUnknown", { agent: agent.name }));
  const lines = [words[1], provider ? [t("settings.routing", { provider }), endpoint].filter(Boolean).join(" · ") : null].filter(Boolean);
  return (
    <>
      {signIn?.error && !readOnly ? <div className="px-4 py-3"><Failure reason={signIn.error} /></div> : null}
      {several && !readOnly ? (
        <Providers agent={agent} onSignIn={start} onSignOut={(methodId) => setLeaving({ methodId })} />
      ) : state === "required" && !readOnly ? (
        <div className="pt-3 pb-1.5">
          <div className="px-4 pb-1.5">
            <div className="text-sm font-medium">{t("composer.needsSignIn")}</div>
            <p className="mt-0.5 text-xs text-muted-foreground">{t("agents.signInIntro", { agent: harnessName(agent.id) ?? agent.name })}</p>
          </div>
          {methods.map((method) => (
            <button key={method.id} type="button" onClick={() => start(method.id)} className="mx-1.5 flex min-h-10 w-[calc(100%-0.75rem)] cursor-pointer items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left hover:bg-accent">
              <MethodIcon method={method} />
              <span className="min-w-0 flex-1">
                <span className="block text-sm font-medium">{methodName(agent.id, method, t)}</span>
                {method.description && methodName(agent.id, method, t) === method.name ? <span className="block text-xs text-muted-foreground">{method.description}</span> : null}
              </span>
              <ChevronRightIcon className="size-3.5 shrink-0 text-muted-foreground/70" />
            </button>
          ))}
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 px-4 py-3">
          <div className="min-w-0 flex-1 basis-44">
            <div className="truncate text-sm font-medium" title={title}>{title}</div>
            {lines.map((line) => <div key={line} className="truncate text-xs text-muted-foreground" title={line ?? undefined}>{line}</div>)}
          </div>
          {readOnly ? null : (
            <div className="flex shrink-0 gap-2">
              {methods.length > 0 ? (
                <Menu>
                  <MenuTrigger render={<Button size="sm" variant="outline" />}>
                    {t(state === "ok" ? "agents.switchAccount" : "native.signInTitle")}
                    <ChevronDownIcon />
                  </MenuTrigger>
                  <MenuPopup align="end">
                    {methods.map((method) => (
                      <MenuItem key={method.id} onClick={() => start(method.id)}>
                        <MethodIcon method={method} />
                        {methodName(agent.id, method, t)}
                      </MenuItem>
                    ))}
                  </MenuPopup>
                </Menu>
              ) : null}
              {agent.auth.canSignOut ? <Button size="sm" variant="destructive-outline" onClick={() => setLeaving({ methodId: null })}>{t("agents.signOut")}</Button> : null}
            </div>
          )}
        </div>
      )}
      <Dialog open={!!leaving} onOpenChange={(open) => { if (!open && !busy) setLeaving(null); }}>
        <DialogPopup className="max-w-sm">
          <div className="flex flex-col gap-4 p-5">
            <div className="flex flex-col gap-1 pe-8">
              <DialogTitle>{t("agents.signOut")}</DialogTitle>
              <DialogDescription>{t(ownFolder ? "agents.signOutOwn" : "agents.signOutShared", { agent: agent.name })}</DialogDescription>
            </div>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" disabled={busy} onClick={() => setLeaving(null)}>{t("common.cancel")}</Button>
              <Button variant="destructive" disabled={busy} onClick={signOut}>{busy ? <Spinner className="size-3.5" /> : null}{t("agents.signOut")}</Button>
            </div>
          </div>
        </DialogPopup>
      </Dialog>
    </>
  );
}

/** An agent that keeps a sign-in for each provider. Those in use come first, API keys last. */
function Providers({ agent, onSignIn, onSignOut }: { agent: AgentInfo; onSignIn: (id: string) => void; onSignOut: (id: string) => void }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const { methods } = agent.auth;
  // Once the agent has models, none of the other providers is needed.
  const settled = agent.auth.state === "ok";
  const used = methods.filter((method) => method.signedIn);
  const accounts = methods.filter((method) => !method.signedIn && !method.description && !settled);
  const keys = methods.filter((method) => !method.signedIn && (method.description || settled));
  const row = (method: AuthMethod) => (
    <div key={method.id} className="flex min-h-11 items-center gap-2.5 px-4 py-1.5">
      <span className="min-w-0 truncate text-sm">{method.name}</span>
      {method.signedIn ? <Badge variant="success">{t("settings.authOk")}</Badge> : method.description ? <span className="text-xs text-muted-foreground">{method.description}</span> : null}
      <Button
        className="ms-auto"
        size="sm"
        variant={method.signedIn ? "ghost" : "outline"}
        aria-label={`${t(method.signedIn ? "agents.signOut" : "native.signInTitle")} ${method.name}`}
        onClick={() => (method.signedIn ? onSignOut : onSignIn)(method.id)}
      >
        {t(method.signedIn ? "agents.signOut" : "native.signInTitle")}
      </Button>
    </div>
  );
  return (
    <>
      <p className="px-4 py-3 text-xs text-muted-foreground">{t("agents.providersHint", { agent: agent.name })}</p>
      {[...used, ...accounts].map(row)}
      {keys.length > 0 ? (
        <button type="button" aria-expanded={open} onClick={() => setOpen(!open)} className="flex w-full cursor-pointer items-center gap-2 px-4 py-2.5 text-left text-sm hover:bg-accent/50">
          <ChevronDownIcon className={cn("size-3.5 text-muted-foreground transition-transform", !open && "-rotate-90")} />
          {t("agents.moreProviders", { n: keys.length })}
        </button>
      ) : null}
      {open ? keys.map(row) : null}
    </>
  );
}
