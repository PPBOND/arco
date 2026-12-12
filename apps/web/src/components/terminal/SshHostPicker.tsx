import { CornerDownLeftIcon, FileCogIcon, KeyRoundIcon, LoaderCircleIcon, PencilIcon, RectangleEllipsisIcon, ServerIcon, SquareTerminalIcon, Trash2Icon, type IconComponent } from "~/components/icons";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { forgetSshTarget, usePrefs, type SshLoginPref } from "~/state/prefs";
import { Kbd } from "../ui/primitives";
import { SshLoginForm } from "./SshLoginForm";
import { forgetSshPasswords, openSshConfig, sshHosts, type SshHost, type SshLogin, type SshStart } from "./SshSurface";

/** One list like Winc's: hosts Arco connected to first, then those only in the SSH config.
 * Only Arco's own records can be removed; the config file is never written. */
type Row = { typed: boolean; target: string; detail: string; removable: boolean };

/** A saved key, or a password kept in the Windows credential store, signs in without asking. */
export function savedLogin(target: string, saved: SshLoginPref | undefined): SshLogin | null {
  if (saved?.auth === "private_key") {
    return { target, authentication: "private_key", remember_password: false, password: null, identity: saved.identity ?? null };
  }
  if (saved?.auth === "password" && saved.remember) {
    return { target, authentication: "password", remember_password: true, password: null, identity: null };
  }
  return null;
}

function RowAction({ label, icon: Icon, danger = false, onClick }: { label: string; icon: IconComponent; danger?: boolean; onClick: () => void }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      aria-label={label}
      title={label}
      className={cn(
        "inline-flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground/70 transition-colors hover:bg-background/80",
        danger ? "hover:text-error" : "hover:text-foreground",
      )}
      onClick={(event) => {
        event.stopPropagation();
        onClick();
      }}
    >
      <Icon className="size-3.5" />
    </button>
  );
}

export function SshHostPicker({ connecting, error, target, onTarget, onConnect, onClearError, onDismiss }: {
  connecting: string | null;
  error: string;
  /** The host whose sign-in form is shown; null shows the host list. */
  target: string | null;
  onTarget: (target: string | null) => void;
  onConnect: (login: SshLogin) => Promise<SshStart>;
  onClearError: () => void;
  onDismiss: () => void;
}) {
  const t = useT();
  const recent = usePrefs((state) => state.sshRecent);
  const logins = usePrefs((state) => state.sshLogins);
  const [hosts, setHosts] = useState<SshHost[] | null>(null);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const [nativePending, setNativePending] = useState(false);
  const [nativeError, setNativeError] = useState("");
  const card = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let live = true;
    sshHosts().then((found) => { if (live) setHosts(found); }, () => { if (live) setHosts([]); });
    return () => { live = false; };
  }, []);

  useEffect(() => {
    const onPointerDown = (event: globalThis.PointerEvent) => {
      if (connecting !== null || nativePending) return;
      if (event.target instanceof Element && !card.current?.contains(event.target) && !event.target.closest("[data-ssh-picker-trigger]")) {
        onDismiss();
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    return () => window.removeEventListener("pointerdown", onPointerDown, true);
  }, [connecting, nativePending, onDismiss]);

  const rows = useMemo(() => {
    const needle = query.trim().toLowerCase();
    const detail = new Map((hosts ?? []).map((host) => [host.alias, host.detail]));
    const matches = (target: string) => !needle || target.toLowerCase().includes(needle) || (detail.get(target) ?? "").toLowerCase().includes(needle);
    const out: Row[] = [];
    const typed = query.trim();
    if (typed && !/\s/.test(typed) && !recent.includes(typed) && !detail.has(typed)) out.push({ typed: true, target: typed, detail: "", removable: false });
    for (const target of recent) {
      if (matches(target)) out.push({ typed: false, target, detail: detail.get(target) ?? "", removable: !detail.has(target) });
    }
    for (const host of hosts ?? []) {
      if (!recent.includes(host.alias) && matches(host.alias)) out.push({ typed: false, target: host.alias, detail: host.detail, removable: false });
    }
    return out;
  }, [hosts, query, recent]);

  const selected = Math.min(active, Math.max(0, rows.length - 1));
  useEffect(() => {
    list.current?.querySelector(`[data-row="${selected}"]`)?.scrollIntoView({ block: "nearest" });
  }, [selected]);

  const choose = (row: Row | undefined, changeLogin = false) => {
    if (!row || connecting || nativePending) return;
    setNativeError("");
    onClearError();
    const login = changeLogin ? null : savedLogin(row.target, logins[row.target]);
    if (!login) {
      onTarget(row.target);
      return;
    }
    // A failed start opens the form with the error, so the sign-in can be changed there.
    void onConnect(login).then((result) => { if (result === "failed") onTarget(row.target); });
  };

  const remove = (row: Row | undefined) => {
    if (!row?.removable || connecting || nativePending) return;
    setNativeError("");
    onClearError();
    forgetSshTarget(row.target);
    void forgetSshPasswords(row.target).catch((failure: unknown) => setNativeError(String(failure)));
  };

  async function editConfig() {
    setNativeError("");
    setNativePending(true);
    try {
      await openSshConfig();
      onDismiss();
    } catch (failure) {
      setNativeError(String(failure));
    } finally {
      setNativePending(false);
    }
  }

  const items: ReactNode[] = [];
  rows.forEach((row, index) => {
    const Icon = row.typed ? CornerDownLeftIcon : ServerIcon;
    const saved = savedLogin(row.target, logins[row.target]);
    const Method = saved?.authentication === "password" ? RectangleEllipsisIcon : KeyRoundIcon;
    items.push(
      <div
        key={`${row.typed ? "typed" : "host"}-${row.target}`}
        id={`ssh-host-${index}`}
        data-row={index}
        role="option"
        aria-selected={index === selected}
        className="group flex h-8 cursor-pointer items-center gap-2.5 rounded-lg px-2.5 text-sm aria-selected:bg-accent aria-selected:text-accent-foreground"
        onMouseMove={() => setActive(index)}
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => choose(row)}
      >
        <Icon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 shrink truncate font-mono text-[13px]">
          {row.typed ? t("ssh.connectTo", { target: row.target }) : row.target}
        </span>
        {row.detail ? <span className="min-w-0 flex-1 truncate font-mono text-xs text-muted-foreground">{row.detail}</span> : <span className="flex-1" />}
        {saved ? (
          <Method
            aria-label={t(saved.authentication === "password" ? "ssh.password" : "ssh.privateKey")}
            className="size-3.5 shrink-0 text-muted-foreground/50"
          />
        ) : null}
        {row.typed ? null : (
          <span className="hidden shrink-0 items-center gap-0.5 group-hover:flex group-aria-selected:flex">
            <RowAction label={t("ssh.changeLogin")} icon={PencilIcon} onClick={() => choose(row, true)} />
            {row.removable ? <RowAction label={t("ssh.removeHost")} icon={Trash2Icon} danger onClick={() => remove(row)} /> : null}
          </span>
        )}
        <kbd className="hidden shrink-0 items-center gap-1 text-[11px] text-muted-foreground group-aria-selected:inline-flex">
          {t("ssh.connect")} <CornerDownLeftIcon className="size-3" />
        </kbd>
      </div>,
    );
  });

  return (
    <div className="pointer-events-none absolute inset-x-0 top-12 z-40 flex justify-center px-3">
      <div
        ref={card}
        role="dialog"
        aria-label={t("ssh.title")}
        data-ssh-terminal-surface
        className="pointer-events-auto flex max-h-[min(22rem,52vh)] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-xl"
      >
        {target !== null ? (
          <SshLoginForm
            key={target}
            target={target}
            connecting={connecting !== null}
            error={error}
            onBack={() => { onClearError(); onTarget(null); }}
            onConnect={onConnect}
            onNativePending={setNativePending}
          />
        ) : (
          <>
            <div className="flex h-11 shrink-0 items-center gap-2.5 border-b border-border/80 px-3.5">
              {connecting !== null ? (
                <LoaderCircleIcon className="size-4 shrink-0 animate-spin text-muted-foreground" />
              ) : (
                <SquareTerminalIcon className="size-4 shrink-0 text-muted-foreground" />
              )}
              <input
                autoFocus
                role="combobox"
                aria-expanded
                aria-controls="ssh-host-list"
                aria-activedescendant={rows.length ? `ssh-host-${selected}` : undefined}
                aria-label={t("ssh.host")}
                placeholder={t("ssh.host")}
                className="h-full min-w-0 flex-1 bg-transparent font-mono text-[13px] outline-none placeholder:font-sans placeholder:text-muted-foreground/70"
                autoComplete="off" autoCapitalize="off" spellCheck={false} maxLength={255}
                disabled={connecting !== null}
                value={connecting ?? query}
                onChange={(event) => { setQuery(event.target.value); setActive(0); }}
                onKeyDown={(event) => {
                  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
                    event.preventDefault();
                    if (rows.length) setActive((selected + (event.key === "ArrowDown" ? 1 : rows.length - 1)) % rows.length);
                  } else if (event.key === "Enter") {
                    event.preventDefault();
                    choose(rows[selected], event.shiftKey);
                  } else if (event.key === "Delete" && event.shiftKey && rows[selected]?.removable) {
                    event.preventDefault();
                    remove(rows[selected]);
                  } else if (event.key === "Escape" && connecting === null && !nativePending) {
                    event.preventDefault();
                    event.stopPropagation();
                    onDismiss();
                  }
                }}
              />
              {connecting !== null ? (
                <span className="shrink-0 text-xs text-muted-foreground">{t("ssh.connecting")}</span>
              ) : (
                <Kbd className="max-sm:hidden">Esc</Kbd>
              )}
            </div>
            {nativeError || error ? <p role="alert" className="shrink-0 truncate border-b border-border/60 bg-error/5 px-3.5 py-1.5 text-xs text-error" title={nativeError || error}>{nativeError || error}</p> : null}
            <div ref={list} id="ssh-host-list" role="listbox" aria-label={t("ssh.title")} className="min-h-0 flex-1 overflow-y-auto p-1.5">
              {items}
              {hosts !== null && rows.length === 0 ? (
                <p className="px-2.5 py-4 text-xs text-muted-foreground">{t("ssh.noHosts")}</p>
              ) : null}
            </div>
            <button
              type="button"
              disabled={connecting !== null || nativePending}
              className="flex h-9 shrink-0 items-center gap-2 border-t border-border/60 px-3.5 text-left text-xs text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40"
              onClick={() => void editConfig()}
            >
              <FileCogIcon className="size-3.5" />
              {t("ssh.openConfig")}
            </button>
          </>
        )}
      </div>
    </div>
  );
}
