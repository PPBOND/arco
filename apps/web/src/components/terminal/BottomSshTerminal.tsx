import { CheckIcon, ChevronDownIcon, LoaderCircleIcon, PanelRightCloseIcon, PanelRightOpenIcon, PlusIcon, ServerIcon, SquareTerminalIcon, XIcon } from "~/components/icons";
import { useCallback, useEffect, useRef, useState, type PointerEvent, type ReactNode } from "react";
import { useT } from "~/i18n";
import { cn } from "~/lib/utils";
import { rememberSshTarget, setSshSessionList, usePrefs, useSshBackground } from "~/state/prefs";
import { Button } from "../ui/button";
import { SshHostPicker, savedLogin } from "./SshHostPicker";
import { SshSurface, terminalInvoke, type SshLogin, type SshStart } from "./SshSurface";
import { terminalSize } from "./terminalFrame";

const DEFAULT_HEIGHT = 280;
const MIN_HEIGHT = 160;
const CHAT_ROOM = 236;
const MAX_INPUT = 64 * 1024;
const MAX_SESSIONS = 8;
let nextSessionId = 0;

type Connection = {
  id: number;
  target: string;
  /** Tells sessions on one host apart; kept for the session's life so labels never shift. */
  ordinal: number;
  ready: boolean;
  exit: number | null;
  error: string;
};

type SendQueue = { tail: Promise<void>; queued: number };

function Action({ label, onClick, disabled, trigger, children }: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  trigger?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      data-ssh-picker-trigger={trigger ? "" : undefined}
      className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-40 [&_svg]:size-3.5"
      onClick={onClick}
    >
      {children}
    </button>
  );
}

function StatusDot({ session }: { session: Connection }) {
  if (!session.ready) return <LoaderCircleIcon className="size-3 shrink-0 animate-spin text-muted-foreground" />;
  return <span className={cn("size-1.5 shrink-0 rounded-full", session.exit === null ? "bg-emerald-500" : "bg-muted-foreground/50")} />;
}

/** Closes a header menu on a press outside it or on Escape. */
function useMenuDismiss(open: boolean, menu: React.RefObject<HTMLElement | null>, close: () => void) {
  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: globalThis.PointerEvent) => {
      if (event.target instanceof Node && !menu.current?.contains(event.target)) close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.stopPropagation();
        close();
      }
    };
    window.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [open, menu, close]);
}

/** The session to show after one closes: the next one opened after it, else the newest. Ids grow in opening order. */
function nextSession(live: ReadonlySet<number>, closed: number) {
  let after: number | null = null;
  let newest: number | null = null;
  for (const id of live) {
    if (id > closed && (after === null || id < after)) after = id;
    if (newest === null || id > newest) newest = id;
  }
  return after ?? newest;
}

/** The smallest number no open session on the host uses: a closed session's number is reused, the others keep theirs. */
function freeOrdinal(sessions: Connection[], target: string) {
  const used = new Set(sessions.filter((session) => session.target === target).map((session) => session.ordinal));
  let ordinal = 1;
  while (used.has(ordinal)) ordinal += 1;
  return ordinal;
}

function sessionLabel(target: string, ordinal: number) {
  return ordinal > 1 ? `${target} (${ordinal})` : target;
}

/** The host truncates; the number after it stays visible. */
function SessionName({ target, ordinal }: { target: string; ordinal: number }) {
  return (
    <span className="flex min-w-0 flex-1 items-baseline gap-1 font-mono text-xs">
      <span className="min-w-0 truncate">{target}</span>
      {ordinal > 1 ? <span className="shrink-0 tabular-nums text-muted-foreground">({ordinal})</span> : null}
    </span>
  );
}

type MenuPlace = { up: boolean; maxHeight: number };
const MENU_GAP = 8;
/** The tallest header menu: a heading, a 12rem list, a divider and one more row. */
const MENU_HEIGHT = 264;

/** Header menus open downward, or upward when a low panel leaves too little room below; the height fits the side taken. */
function placeMenu(anchor: HTMLElement | null): MenuPlace {
  const rect = anchor?.getBoundingClientRect();
  if (!rect) return { up: false, maxHeight: MENU_HEIGHT };
  const below = window.innerHeight - rect.bottom - MENU_GAP;
  const above = rect.top - MENU_GAP;
  const up = below < MENU_HEIGHT && above > below;
  return { up, maxHeight: Math.floor(up ? above : below) };
}

/** The sessions beside the terminal, as in VS Code's terminal list; shown once there are two. */
function SessionList({ sessions, selectedId, closingIds, onSelect, onClose }: {
  sessions: Connection[];
  selectedId: number | null;
  closingIds: ReadonlySet<number>;
  onSelect: (id: number) => void;
  onClose: (id: number) => void;
}) {
  const t = useT();
  return (
    <nav aria-label={t("ssh.sessions")} className="flex w-44 shrink-0 flex-col gap-px overflow-y-auto border-s border-border/60 bg-muted/20 p-1 @max-[34rem]:hidden">
      {sessions.map((session) => {
        const current = session.id === selectedId;
        const { ordinal } = session;
        const name = sessionLabel(session.target, ordinal);
        return (
          <div key={session.id} className={cn("group flex h-7 shrink-0 items-center rounded-md pe-0.5",
            current ? "bg-accent text-accent-foreground" : "text-muted-foreground hover:bg-accent/60 hover:text-foreground")}>
            <button type="button" aria-current={current || undefined} title={name}
              className="flex h-full min-w-0 flex-1 items-center gap-2 ps-2 text-start text-xs"
              onClick={() => onSelect(session.id)}>
              <StatusDot session={session} />
              <SessionName target={session.target} ordinal={ordinal} />
            </button>
            <button type="button" aria-label={`${t("ssh.disconnect")} ${name}`} title={t("ssh.disconnect")}
              disabled={closingIds.has(session.id)}
              className="inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground/70 opacity-0 transition-opacity hover:bg-background/80 hover:text-foreground focus-visible:opacity-100 disabled:opacity-40 group-hover:opacity-100"
              onClick={() => onClose(session.id)}>
              <XIcon className="size-3" />
            </button>
          </div>
        );
      })}
    </nav>
  );
}

export default function BottomSshTerminal() {
  const t = useT();
  const background = useSshBackground();
  const [open, setOpen] = useState(false);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [height, setHeight] = useState(DEFAULT_HEIGHT);
  const [sessions, setSessions] = useState<Connection[]>([]);
  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [connecting, setConnecting] = useState<string | null>(null);
  const [closingIds, setClosingIds] = useState<ReadonlySet<number>>(new Set());
  const [pickerError, setPickerError] = useState("");
  const [menuOpen, setMenuOpen] = useState(false);
  const [hostMenuOpen, setHostMenuOpen] = useState(false);
  const [menuPlace, setMenuPlace] = useState<MenuPlace>({ up: false, maxHeight: MENU_HEIGHT });
  /** A host chosen outside the picker that still needs a sign-in; the picker opens on its form. */
  const [pickerTarget, setPickerTarget] = useState<string | null>(null);
  const recent = usePrefs((state) => state.sshRecent);
  const logins = usePrefs((state) => state.sshLogins);
  const listShown = usePrefs((state) => state.sshSessionList);
  const content = useRef<HTMLDivElement>(null);
  const pane = useRef<HTMLElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const hostMenu = useRef<HTMLDivElement>(null);
  const liveIds = useRef(new Set<number>());
  const queues = useRef(new Map<number, SendQueue>());

  const selected = selectedId === null ? null : sessions.find((item) => item.id === selectedId) ?? null;
  const anyLive = sessions.some((item) => item.ready && item.exit === null);
  const full = sessions.length >= MAX_SESSIONS;
  const menuStyle = { maxHeight: menuPlace.maxHeight };
  const menuSide = menuPlace.up ? "bottom-full mb-1" : "top-full mt-1";

  useMenuDismiss(menuOpen, menu, useCallback(() => setMenuOpen(false), []));
  useMenuDismiss(hostMenuOpen, hostMenu, useCallback(() => setHostMenuOpen(false), []));

  const updateSession = useCallback((id: number, patch: Partial<Connection>) => {
    setSessions((list) => list.map((item) => (item.id === id ? { ...item, ...patch } : item)));
  }, []);

  const clearPickerError = useCallback(() => setPickerError(""), []);

  const dismissPicker = useCallback(() => {
    setPickerOpen(false);
    setPickerError("");
  }, []);

  const openPicker = useCallback((target: string | null = null) => {
    setMenuOpen(false);
    setHostMenuOpen(false);
    setPickerError("");
    setPickerTarget(target);
    setPickerOpen(true);
  }, []);

  /** Starts another session on a host: at once with its saved sign-in, else on the picker's form. */
  function openTarget(target: string) {
    setHostMenuOpen(false);
    const login = savedLogin(target, logins[target]);
    if (!login) {
      openPicker(target);
      return;
    }
    void connect(login).then((result) => {
      if (result !== "failed") return;
      setPickerTarget(target);
      setPickerOpen(true);
    });
  }

  async function connect(login: SshLogin): Promise<SshStart> {
    const destination = login.target;
    if (!content.current || liveIds.current.size >= MAX_SESSIONS || connecting !== null) return "failed";
    const id = ++nextSessionId;
    liveIds.current.add(id);
    const size = terminalSize(content.current);
    const created: Connection = { id, target: destination, ordinal: freeOrdinal(sessions, destination), ready: false, exit: null, error: "" };
    setConnecting(destination);
    setSessions((list) => [...list, created]);
    setPickerError("");
    setMenuOpen(false);
    try {
      await terminalInvoke(id, { op: "connect", ...login, background: parseInt(background.slice(1), 16), ...size });
      if (liveIds.current.has(id)) {
        updateSession(id, { ready: true });
        setSelectedId(id);
        setPickerOpen(false);
        rememberSshTarget(destination);
        return "started";
      }
      await terminalInvoke(id, { op: "close" });
      return "cancelled";
    } catch (failure) {
      if (!liveIds.current.has(id)) return "cancelled";
      liveIds.current.delete(id);
      queues.current.delete(id);
      setSessions((list) => list.filter((item) => item.id !== id));
      setSelectedId((current) => (current === id ? nextSession(liveIds.current, id) : current));
      setPickerError(String(failure));
      return "failed";
    } finally {
      setConnecting(null);
    }
  }

  async function closeSession(id: number, foldWhenEmpty: boolean) {
    if (!liveIds.current.has(id)) return;
    liveIds.current.delete(id);
    queues.current.delete(id);
    // liveIds is current even while other closes are in flight; the rendered list may not be.
    const shouldFold = foldWhenEmpty && liveIds.current.size === 0;
    setMenuOpen(false);
    setClosingIds((set) => new Set(set).add(id));
    if (shouldFold) {
      setPickerOpen(false);
      setOpen(false);
      toggle.current?.focus();
    }
    try {
      await terminalInvoke(id, { op: "close" });
      setSessions((list) => list.filter((item) => item.id !== id));
      setSelectedId((current) => (current === id ? nextSession(liveIds.current, id) : current));
    } catch (failure) {
      liveIds.current.add(id);
      if (shouldFold) setOpen(true);
      updateSession(id, { error: String(failure) });
    } finally {
      setClosingIds((set) => {
        const next = new Set(set);
        next.delete(id);
        return next;
      });
    }
  }

  function closeCurrent() {
    setMenuOpen(false);
    if (selected) {
      void closeSession(selected.id, true);
      return;
    }
    setPickerError("");
    setPickerOpen(false);
    setOpen(false);
    toggle.current?.focus();
  }

  const send = useCallback((id: number, text: string, paste = false) => {
    if (!liveIds.current.has(id)) return;
    let queue = queues.current.get(id);
    if (!queue) {
      queue = { tail: Promise.resolve(), queued: 0 };
      queues.current.set(id, queue);
    }
    // A UTF-16 unit encodes to at most 3 UTF-8 bytes, so keystrokes skip the byte count.
    if (queue.queued >= 24 || text.length > MAX_INPUT || (text.length * 3 > MAX_INPUT && new TextEncoder().encode(text).length > MAX_INPUT)) {
      updateSession(id, { error: t("ssh.inputLimit") });
      return;
    }
    queue.queued++;
    queue.tail = queue.tail.then(async () => {
      if (liveIds.current.has(id)) await terminalInvoke(id, { op: "input", text, paste });
    }).catch((failure) => {
      if (liveIds.current.has(id)) updateSession(id, { error: String(failure) });
    }).finally(() => { queue.queued--; });
  }, [t, updateSession]);

  const onSessionExit = useCallback((id: number, code: number) => {
    updateSession(id, { exit: code });
  }, [updateSession]);

  const onSessionError = useCallback((id: number, message: string) => {
    updateSession(id, { error: message });
  }, [updateSession]);

  const maxHeight = () => {
    const available = pane.current?.parentElement?.clientHeight ?? window.innerHeight;
    return Math.floor(Math.min(available * 0.7, available - CHAT_ROOM));
  };
  const setPaneHeight = (next: number) => setHeight(Math.min(maxHeight(), Math.max(MIN_HEIGHT, next)));
  const drag = useRef<{ id: number; y: number; height: number } | null>(null);
  const guide = useRef<HTMLDivElement>(null);
  const finish = (event: PointerEvent<HTMLDivElement>) => {
    const start = drag.current;
    if (!start || start.id !== event.pointerId) return;
    drag.current = null;
    if (guide.current) guide.current.hidden = true;
    if (event.type === "pointerup" && event.clientY !== start.y) {
      setPaneHeight(start.height + start.y - event.clientY);
    }
  };

  const live = selected?.ready === true;

  return (
    <>
      {open && pickerOpen ? (
        <SshHostPicker
          connecting={connecting}
          error={pickerError}
          target={pickerTarget}
          onTarget={setPickerTarget}
          onConnect={connect}
          onClearError={clearPickerError}
          onDismiss={dismissPicker}
        />
      ) : null}
      {open && (
        <section
          id="ssh-terminal-panel"
          ref={pane}
          aria-label={t("ssh.title")}
          data-ssh-terminal-surface
          className="@container relative flex min-h-0 shrink-0 flex-col border-t border-border bg-background"
          style={{ height: `min(${height}px, 70%, calc(100% - ${CHAT_ROOM}px))` }}
        >
          <div
            ref={guide}
            hidden
            aria-hidden
            className="pointer-events-none absolute inset-x-0 top-0 z-30 h-0.5 bg-ring will-change-transform"
          />
          <div
            role="separator"
            aria-orientation="horizontal"
            aria-label={t("ssh.resize")}
            aria-valuenow={height}
            aria-valuemin={MIN_HEIGHT}
            aria-valuemax={maxHeight()}
            tabIndex={0}
            className="absolute inset-x-0 -top-1 z-20 h-2 touch-none cursor-row-resize outline-none transition-colors hover:bg-ring/25 focus-visible:bg-ring/40"
            onPointerDown={(event) => {
              if (event.button !== 0 || drag.current || !pane.current) return;
              event.preventDefault();
              event.currentTarget.setPointerCapture(event.pointerId);
              drag.current = { id: event.pointerId, y: event.clientY, height: pane.current.clientHeight };
              if (guide.current) {
                guide.current.style.transform = "";
                guide.current.hidden = false;
              }
            }}
            onPointerMove={(event) => {
              const start = drag.current;
              if (!start || start.id !== event.pointerId || !guide.current) return;
              const next = Math.min(maxHeight(), Math.max(MIN_HEIGHT, start.height + start.y - event.clientY));
              guide.current.style.transform = `translateY(${start.height - next}px)`;
            }}
            onPointerUp={finish}
            onPointerCancel={finish}
            onLostPointerCapture={finish}
            onDoubleClick={() => setPaneHeight(DEFAULT_HEIGHT)}
            onKeyDown={(event) => {
              const clamp = (next: number) => Math.min(maxHeight(), Math.max(MIN_HEIGHT, next));
              switch (event.key) {
                case "ArrowUp": setHeight((current) => clamp(current + 24)); break;
                case "ArrowDown": setHeight((current) => clamp(current - 24)); break;
                case "Home": setHeight(MIN_HEIGHT); break;
                case "End": setHeight(maxHeight()); break;
                default: return;
              }
              event.preventDefault();
            }}
          />
          <header className="flex h-8 shrink-0 items-center justify-between gap-2 border-b border-border/60 bg-muted/25 px-2 select-none">
            <div className="flex min-w-0 items-center gap-2">
              {sessions.length > 0 ? (
                <div ref={menu} className="relative min-w-0">
                  <button
                    type="button"
                    aria-haspopup="menu"
                    aria-expanded={menuOpen}
                    aria-label={t("ssh.switchHost")}
                    title={t("ssh.switchHost")}
                    className={cn(
                      "inline-flex h-6 max-w-60 items-center gap-1.5 rounded-md border border-transparent px-1.5 text-xs transition-colors",
                      "hover:bg-accent hover:text-foreground",
                      menuOpen && "border-border/80 bg-accent text-foreground",
                    )}
                    onClick={() => { setHostMenuOpen(false); setMenuPlace(placeMenu(menu.current)); setMenuOpen((was) => !was); }}
                  >
                    {selected ? (
                      <>
                        <StatusDot session={selected} />
                        <SessionName target={selected.target} ordinal={selected.ordinal} />
                      </>
                    ) : (
                      <>
                        <ServerIcon className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="truncate text-xs text-muted-foreground">{t("ssh.title")}</span>
                      </>
                    )}
                    {sessions.length > 1 ? (
                      <span className="shrink-0 rounded bg-muted px-1 font-mono text-[10px] leading-4 text-muted-foreground">
                        {sessions.length}
                      </span>
                    ) : null}
                    <ChevronDownIcon className="size-3 shrink-0 text-muted-foreground" />
                  </button>
                  {menuOpen ? (
                    <div
                      role="menu"
                      aria-label={t("ssh.switchHost")}
                      style={menuStyle}
                      className={cn("absolute left-0 z-30 flex w-64 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-md", menuSide)}
                    >
                      <div role="presentation" className="shrink-0 px-2 py-1 text-[11px] font-medium text-muted-foreground/80">
                        {t("ssh.sessions")}
                      </div>
                      <div className="max-h-48 min-h-0 overflow-y-auto">
                        {sessions.map((session) => {
                          const current = session.id === selectedId;
                          const { ordinal } = session;
                          const name = sessionLabel(session.target, ordinal);
                          return (
                            <div
                              key={session.id}
                              className={cn(
                                "group flex h-7 items-center gap-1 rounded-md pr-1",
                                current ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
                              )}
                            >
                              <button
                                type="button"
                                role="menuitemradio"
                                aria-checked={current}
                                className="flex min-w-0 flex-1 items-center gap-2 px-2 text-left text-xs"
                                onClick={() => {
                                  setSelectedId(session.id);
                                  setPickerOpen(false);
                                  setMenuOpen(false);
                                }}
                              >
                                <StatusDot session={session} />
                                <SessionName target={session.target} ordinal={ordinal} />
                                {current ? <CheckIcon className="size-3 shrink-0 text-muted-foreground" /> : null}
                              </button>
                              <button
                                type="button"
                                aria-label={`${t("ssh.disconnect")} ${name}`}
                                title={t("ssh.disconnect")}
                                disabled={closingIds.has(session.id)}
                                className="inline-flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground/70 transition-colors hover:bg-background/80 hover:text-foreground disabled:opacity-40"
                                onClick={(event) => {
                                  event.stopPropagation();
                                  void closeSession(session.id, true);
                                }}
                              >
                                <XIcon className="size-3" />
                              </button>
                            </div>
                          );
                        })}
                      </div>
                      <div className="my-1 h-px shrink-0 bg-border/60" />
                      <button
                        type="button"
                        role="menuitem"
                        data-ssh-picker-trigger=""
                        disabled={full}
                        className="flex h-7 w-full shrink-0 items-center gap-2 rounded-md px-2 text-xs text-foreground transition-colors hover:bg-accent disabled:opacity-40"
                        onClick={() => openPicker()}
                      >
                        <PlusIcon className="size-3.5 text-muted-foreground" />
                        <span>{t("ssh.newConnection")}</span>
                      </button>
                    </div>
                  ) : null}
                </div>
              ) : (
                <span className="inline-flex items-center gap-1.5 px-1 text-xs font-medium text-muted-foreground">
                  <SquareTerminalIcon className="size-3.5 shrink-0" />
                  <span>{t("ssh.title")}</span>
                </span>
              )}
              {live && selected.exit !== null ? (
                <span role="status" className="truncate text-[11px] text-muted-foreground">
                  {t("ssh.exited", { code: selected.exit })}
                </span>
              ) : null}
            </div>
            <div className="flex shrink-0 items-center gap-0.5">
              {sessions.length > 1 ? (
                <button
                  type="button"
                  aria-label={t(listShown ? "ssh.hideSessions" : "ssh.showSessions")}
                  title={t(listShown ? "ssh.hideSessions" : "ssh.showSessions")}
                  aria-expanded={listShown}
                  className="inline-flex size-6 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground @max-[34rem]:hidden [&_svg]:size-3.5"
                  onClick={() => setSshSessionList(!listShown)}
                >
                  {listShown ? <PanelRightCloseIcon /> : <PanelRightOpenIcon />}
                </button>
              ) : null}
              <div ref={hostMenu} className="relative flex items-center">
                <Action
                  label={selected ? t("ssh.newSessionTo", { target: selected.target }) : t("ssh.newConnection")}
                  disabled={full || connecting !== null}
                  trigger
                  onClick={() => (selected ? openTarget(selected.target) : openPicker())}
                >
                  {connecting !== null ? <LoaderCircleIcon className="animate-spin" /> : <PlusIcon />}
                </Action>
                <button
                  type="button"
                  aria-haspopup="menu"
                  aria-expanded={hostMenuOpen}
                  aria-label={t("ssh.chooseHost")}
                  title={t("ssh.chooseHost")}
                  disabled={full || connecting !== null}
                  className={cn(
                    "-ms-0.5 inline-flex h-6 w-4 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:opacity-40",
                    hostMenuOpen && "bg-accent text-foreground",
                  )}
                  onClick={() => { setMenuOpen(false); setMenuPlace(placeMenu(hostMenu.current)); setHostMenuOpen((was) => !was); }}
                >
                  <ChevronDownIcon className="size-3" />
                </button>
                {hostMenuOpen ? (
                  <div
                    role="menu"
                    aria-label={t("ssh.chooseHost")}
                    style={menuStyle}
                    className={cn("absolute right-0 z-30 flex w-60 max-w-[calc(100vw-2rem)] flex-col overflow-hidden rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-md", menuSide)}
                  >
                    {recent.length > 0 ? (
                      <>
                        <div role="presentation" className="shrink-0 px-2 py-1 text-[11px] font-medium text-muted-foreground/80">
                          {t("ssh.recentHosts")}
                        </div>
                        <div className="max-h-48 min-h-0 overflow-y-auto">
                          {recent.map((target) => (
                            <button
                              key={target}
                              type="button"
                              role="menuitem"
                              data-ssh-picker-trigger=""
                              className="flex h-7 w-full items-center gap-2 rounded-md px-2 text-left text-xs transition-colors hover:bg-accent"
                              onClick={() => openTarget(target)}
                            >
                              <ServerIcon className="size-3.5 shrink-0 text-muted-foreground" />
                              <span className="min-w-0 flex-1 truncate font-mono">{target}</span>
                            </button>
                          ))}
                        </div>
                        <div className="my-1 h-px shrink-0 bg-border/60" />
                      </>
                    ) : null}
                    <button
                      type="button"
                      role="menuitem"
                      data-ssh-picker-trigger=""
                      className="flex h-7 w-full shrink-0 items-center gap-2 rounded-md px-2 text-left text-xs transition-colors hover:bg-accent"
                      onClick={() => openPicker()}
                    >
                      <PlusIcon className="size-3.5 shrink-0 text-muted-foreground" />
                      <span>{t("ssh.otherHost")}</span>
                    </button>
                  </div>
                ) : null}
              </div>
              <Action
                label={t("ssh.close")}
                disabled={selected !== null && closingIds.has(selected.id)}
                onClick={closeCurrent}
              >
                <XIcon />
              </Action>
            </div>
          </header>
          <div className="flex min-h-0 flex-1">
            <div ref={content} className="relative flex min-h-0 min-w-0 flex-1 flex-col">
              {live ? (
                <SshSurface
                  key={selected.id}
                  id={selected.id}
                  background={background}
                  send={send}
                  onExit={onSessionExit}
                  onError={onSessionError}
                />
              ) : (
                <div className="flex flex-1 items-center justify-center px-4">
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-ssh-picker-trigger=""
                    onClick={() => openPicker()}
                  >
                    <PlusIcon className="size-3.5" />
                    {t("ssh.newConnection")}
                  </Button>
                </div>
              )}
              {live && selected.error ? (
                <p role="alert" className="absolute bottom-2 left-3 max-w-[70%] truncate rounded-md border border-border/80 bg-background/95 px-2 py-1 text-xs text-error shadow-xs" title={selected.error}>
                  {selected.error}
                </p>
              ) : null}
            </div>
            {listShown && sessions.length > 1 ? (
              <SessionList
                sessions={sessions}
                selectedId={selectedId}
                closingIds={closingIds}
                onSelect={(id) => { setSelectedId(id); setPickerOpen(false); }}
                onClose={(id) => void closeSession(id, true)}
              />
            ) : null}
          </div>
        </section>
      )}
      <div className="flex h-9 shrink-0 items-center justify-end px-2">
        <Button
          ref={toggle}
          type="button"
          size="icon-sm"
          variant="ghost"
          data-ssh-picker-trigger=""
          aria-label={t("ssh.title")}
          title={t("ssh.title")}
          aria-expanded={open}
          aria-controls={open ? "ssh-terminal-panel" : undefined}
          className="relative aria-expanded:bg-accent"
          onClick={() => {
            const next = !open;
            setOpen(next);
            if (next && sessions.length === 0) {
              openPicker();
            } else {
              setMenuOpen(false);
              setHostMenuOpen(false);
              setPickerOpen(false);
            }
          }}
        >
          <SquareTerminalIcon />
          {anyLive && !open ? <span className="absolute right-1 top-1 size-1.5 rounded-full bg-emerald-500" /> : null}
        </Button>
      </div>
    </>
  );
}
