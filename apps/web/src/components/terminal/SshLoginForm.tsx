import { ArrowLeftIcon, CornerDownLeftIcon, FileKeyIcon, KeyRoundIcon, LoaderCircleIcon, RectangleEllipsisIcon, ServerIcon, XIcon } from "~/components/icons";
import { useLayoutEffect, useRef, useState } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { saveSshLogin, usePrefs, type SshLoginPref } from "~/state/prefs";
import { Button } from "../ui/button";
import { Kbd, Switch } from "../ui/primitives";
import { Segmented } from "../ui/segmented";
import { pickSshIdentity, type SshAuthentication, type SshLogin, type SshStart } from "./SshSurface";

export function SshLoginForm({ target, connecting, error, onBack, onConnect, onNativePending }: {
  target: string;
  connecting: boolean;
  error: string;
  onBack: () => void;
  onConnect: (login: SshLogin) => Promise<SshStart>;
  onNativePending: (pending: boolean) => void;
}) {
  const t = useT();
  const saved = usePrefs((state) => state.sshLogins[target]);
  const [auth, setAuth] = useState<SshAuthentication>(saved?.auth ?? "private_key");
  const [remember, setRemember] = useState(saved?.remember === true);
  const [identity, setIdentity] = useState(saved?.identity ?? null);
  const [password, setPassword] = useState("");
  const [picking, setPicking] = useState(false);
  const [pickError, setPickError] = useState("");
  const submit = useRef<HTMLButtonElement>(null);
  const secret = useRef<HTMLInputElement>(null);
  const busy = connecting || picking;
  // The saved password stays in the Windows credential store; the dots only show that it exists.
  const savedPassword = saved?.auth === "password" && saved.remember === true && remember && !password;

  // Focus what the next keystroke needs: the password, or Enter to connect. Also after a failed attempt.
  useLayoutEffect(() => {
    if (connecting) return;
    if (auth === "password") secret.current?.select();
    else submit.current?.focus({ preventScroll: true });
  }, [auth, connecting]);

  const choice = (): SshLoginPref => auth === "password"
    ? (remember ? { auth, remember } : { auth })
    : (identity ? { auth, identity } : { auth });

  async function browse() {
    setPickError("");
    setPicking(true);
    onNativePending(true);
    try {
      const path = await pickSshIdentity();
      if (path !== null) setIdentity(path);
    } catch (failure) {
      setPickError(String(failure));
    } finally {
      setPicking(false);
      onNativePending(false);
      submit.current?.focus({ preventScroll: true });
    }
  }

  const message = pickError || error;
  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (busy) return;
        const remembered = choice();
        void onConnect({
          target,
          authentication: auth,
          remember_password: auth === "password" && remember,
          password: auth === "password" && password ? password : null,
          identity: auth === "private_key" ? identity : null,
        }).then((result) => { if (result === "started") saveSshLogin(target, remembered); });
      }}
      onKeyDown={(event) => {
        if (event.key !== "Escape" || busy) return;
        event.preventDefault();
        event.stopPropagation();
        onBack();
      }}
    >
      <div className="flex h-11 shrink-0 items-center gap-2 border-b border-border/80 pl-1.5 pr-3.5">
        <Button type="button" size="icon-sm" variant="ghost" aria-label={t("ssh.backToHosts")} title={t("ssh.backToHosts")} disabled={busy} onClick={onBack}>
          <ArrowLeftIcon />
        </Button>
        <ServerIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate font-mono text-[13px]">{target}</span>
        <Kbd className="max-sm:hidden">Esc</Kbd>
      </div>
      <div className="space-y-2.5 px-3.5 py-3">
        <Segmented<SshAuthentication>
          className="w-full [&>button]:flex-1"
          label={t("ssh.authentication")}
          value={auth}
          disabled={busy}
          onChange={setAuth}
          options={[
            { value: "private_key", label: t("ssh.privateKey"), icon: KeyRoundIcon },
            { value: "password", label: t("ssh.password"), icon: RectangleEllipsisIcon },
          ]}
        />
        {auth === "private_key" ? (
          <div className="flex h-9 min-w-0 items-center gap-2 rounded-[var(--control-radius)] border border-input bg-popover pl-2.5 pr-1 shadow-xs/5 dark:bg-input/32">
            <FileKeyIcon className="size-3.5 shrink-0 text-muted-foreground" />
            <span
              className={cn("min-w-0 flex-1 truncate text-xs", identity ? "font-mono text-foreground" : "text-muted-foreground")}
              title={identity ?? undefined}
            >
              {identity ? identity.split(/[\\/]/).pop() : t("ssh.defaultIdentity")}
            </span>
            {identity ? (
              <Button type="button" size="icon-xs" variant="ghost" aria-label={t("ssh.clearIdentity")} title={t("ssh.clearIdentity")} disabled={busy} onClick={() => setIdentity(null)}>
                <XIcon />
              </Button>
            ) : null}
            <Button type="button" size="xs" variant="ghost" disabled={busy} onClick={() => void browse()}>
              {picking ? <LoaderCircleIcon className="animate-spin" /> : null}
              {t("ssh.chooseIdentity")}
            </Button>
          </div>
        ) : (
          <div className="flex h-9 items-center gap-3 rounded-[var(--control-radius)] border border-input bg-popover pl-2.5 pr-2.5 shadow-xs/5 transition-shadow focus-within:border-ring focus-within:ring-2 focus-within:ring-ring/24 dark:bg-input/32">
            <RectangleEllipsisIcon className="size-3.5 shrink-0 text-muted-foreground" />
            <input
              ref={secret}
              type="password"
              aria-label={t("ssh.password")}
              placeholder={savedPassword ? "••••••••" : t("ssh.password")}
              autoComplete="off"
              spellCheck={false}
              maxLength={1023}
              disabled={busy}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
              className={cn(
                "h-full min-w-0 flex-1 bg-transparent font-mono text-[13px] tracking-wide outline-none disabled:opacity-64",
                savedPassword ? "placeholder:text-foreground" : "placeholder:font-sans placeholder:tracking-normal placeholder:text-muted-foreground/70",
              )}
            />
            {savedPassword ? <span className="shrink-0 text-[11px] text-muted-foreground">{t("ssh.savedPassword")}</span> : null}
            <span className="flex shrink-0 items-center gap-2 border-l border-border/70 pl-3 text-xs text-foreground">
              <span id="ssh-remember-password">{t("ssh.rememberPassword")}</span>
              <Switch aria-labelledby="ssh-remember-password" checked={remember} disabled={busy} onCheckedChange={setRemember} />
            </span>
          </div>
        )}
      </div>
      {message ? (
        <p role="alert" className="truncate border-t border-border/60 bg-error/5 px-3.5 py-1.5 text-xs text-error" title={message}>{message}</p>
      ) : null}
      <div className="flex shrink-0 items-center justify-end border-t border-border/60 px-3.5 py-2">
        <Button ref={submit} type="submit" size="sm" disabled={busy}>
          {connecting ? <LoaderCircleIcon className="animate-spin" /> : null}
          {t(connecting ? "ssh.connecting" : "ssh.connect")}
          {connecting ? null : <CornerDownLeftIcon className="opacity-70" />}
        </Button>
      </div>
    </form>
  );
}
