import { ArrowDownToLineIcon } from "~/components/icons";
import { useLayoutEffect, useRef } from "react";
import { useT } from "~/i18n";
import { pageVisible } from "~/lib/desktopChrome";
import { Button } from "../ui/button";
import { CELL_HEIGHT, CELL_WIDTH, INSET, paintFrame, rgb, terminalKey, terminalSize, type Frame } from "./terminalFrame";

export type SshAuthentication = "private_key" | "password";

export type SshLogin = {
  target: string;
  authentication: SshAuthentication;
  remember_password: boolean;
  /** Typed in the form; empty means the saved password, or ssh asks in the terminal. */
  password: string | null;
  identity: string | null;
};

/** How a session start ended: only a failure reopens the sign-in form, and only a start saves the sign-in choice. */
export type SshStart = "started" | "failed" | "cancelled";

type Request =
  | ({ op: "connect"; cols: number; rows: number; background: number } & SshLogin)
  | { op: "frame"; since: number | null; cols: number; rows: number; scroll: number; background: number }
  | { op: "input"; text: string; paste: boolean }
  | { op: "close" };

export type SshHost = { alias: string; detail: string };

async function desktopInvoke(id: number, request: Request | { op: "hosts" | "pick_identity" | "open_config" } | { op: "forget"; target: string }): Promise<unknown> {
  const invoke = window.__TAURI_INTERNALS__?.invoke;
  if (!invoke) throw new Error("SSH terminal requires the Windows desktop app");
  return await invoke("ssh_terminal", { id, request });
}

export async function terminalInvoke(id: number, request: Request): Promise<Frame | null> {
  return await desktopInvoke(id, request) as Frame | null;
}

export async function sshHosts(): Promise<SshHost[]> {
  return await desktopInvoke(0, { op: "hosts" }) as SshHost[];
}

export async function pickSshIdentity(): Promise<string | null> {
  return await desktopInvoke(0, { op: "pick_identity" }) as string | null;
}

export async function openSshConfig(): Promise<void> {
  await desktopInvoke(0, { op: "open_config" });
}

/** Deletes the passwords Arco saved in Windows Credential Manager for this host. */
export async function forgetSshPasswords(target: string): Promise<void> {
  await desktopInvoke(0, { op: "forget", target });
}

export function SshSurface({ id, background, send, onExit, onError }: {
  id: number;
  background: string;
  send: (id: number, text: string, paste?: boolean) => void;
  onExit: (id: number, code: number) => void;
  onError: (id: number, message: string) => void;
}) {
  const t = useT();
  const view = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const cursor = useRef<HTMLDivElement>(null);
  const bottom = useRef<HTMLButtonElement>(null);
  const frame = useRef<Frame | null>(null);
  const composing = useRef(false);
  const scroll = useRef(0);
  const wake = useRef<() => void>(() => {});

  useLayoutEffect(() => {
    input.current?.focus({ preventScroll: true });
  }, [id]);

  useLayoutEffect(() => {
    const node = view.current;
    const drawing = canvas.current;
    const caret = cursor.current;
    const field = input.current;
    const jump = bottom.current;
    if (!node || !drawing || !caret || !field || !jump) return;

    let disposed = false;
    let pending = false;
    let requested = false;
    let timer = 0;
    let lastDpr = 0;
    let lastChange = 0;
    let ended = false;
    let wheelDelta = 0;

    function schedule(delay: number) {
      window.clearTimeout(timer);
      if (!disposed && pageVisible()) timer = window.setTimeout(poll, delay);
    }

    async function poll() {
      if (disposed || pending || !pageVisible() || !node || !drawing || !caret || !field || !jump) return;
      if (ended && !requested) return;
      pending = true;
      requested = false;
      const started = performance.now();
      const dpr = Math.min(window.devicePixelRatio || 1, 3);
      const delta = scroll.current;
      scroll.current = 0;
      try {
        const next = await terminalInvoke(id, {
          op: "frame",
          ...terminalSize(node),
          since: lastDpr === dpr ? frame.current?.revision ?? null : null,
          scroll: delta,
          background: parseInt(background.slice(1), 16),
        });
        if (!next || disposed || !pageVisible()) return;
        lastChange = started;
        lastDpr = dpr;
        frame.current = next;
        paintFrame(drawing, next, dpr);
        node.style.backgroundColor = rgb(next.background);
        jump.hidden = next.offset === 0;
        caret.hidden = next.cursor === null || next.exitCode !== null;
        if (next.cursor) {
          const [row, col, shape] = next.cursor;
          const position = `translate(${INSET + col * CELL_WIDTH}px, ${INSET + row * CELL_HEIGHT}px)`;
          caret.style.transform = position;
          field.style.transform = position;
          caret.dataset.shape = shape;
        }
        if (next.exitCode !== null && !ended) {
          ended = true;
          onExit(id, next.exitCode);
        }
      } catch (error) {
        if (!disposed) {
          ended = true;
          onError(id, String(error));
        }
      } finally {
        pending = false;
        if (requested || !ended) {
          const interval = requested || started - lastChange < 500 ? 32 : 100;
          schedule(Math.max(0, interval - (performance.now() - started)));
        }
      }
    }

    function request() {
      requested = true;
      lastChange = performance.now();
      if (!pending) schedule(0);
    }

    const wheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      event.preventDefault();
      wheelDelta += event.deltaMode === 0 ? event.deltaY / CELL_HEIGHT
        : event.deltaMode === 1 ? event.deltaY : event.deltaY * terminalSize(node).rows;
      const lines = Math.trunc(wheelDelta);
      if (!lines) return;
      wheelDelta -= lines;
      if (frame.current?.altScreen && !ended) {
        const key = frame.current.appCursor ? "\x1bO" : "\x1b[";
        send(id, (key + (lines < 0 ? "A" : "B")).repeat(Math.min(12, Math.abs(lines))));
      } else {
        scroll.current = Math.max(-5_000, Math.min(5_000, scroll.current - lines));
      }
      request();
    };

    wake.current = request;
    const resize = new ResizeObserver(request);
    resize.observe(node);
    node.addEventListener("wheel", wheel, { passive: false });
    window.addEventListener("resize", request);
    window.addEventListener("arco:window-visibility", request);
    document.addEventListener("visibilitychange", request);
    request();
    return () => {
      disposed = true;
      window.clearTimeout(timer);
      resize.disconnect();
      node.removeEventListener("wheel", wheel);
      window.removeEventListener("resize", request);
      window.removeEventListener("arco:window-visibility", request);
      document.removeEventListener("visibilitychange", request);
    };
  }, [id, background, onError, onExit, send]);

  const write = (text: string, paste = false) => {
    if (!text || frame.current?.exitCode != null) return;
    send(id, text, paste);
    wake.current();
  };

  return (
    <div
      ref={view}
      data-ssh-terminal-surface
      className="group relative min-h-0 flex-1 overflow-hidden focus-within:ring-1 focus-within:ring-inset focus-within:ring-ring/50"
      style={{ backgroundColor: background }}
      onClick={() => input.current?.focus({ preventScroll: true })}
    >
      <canvas ref={canvas} aria-hidden className="pointer-events-none absolute left-2 top-2" />
      <div
        ref={cursor}
        aria-hidden
        hidden
        className="pointer-events-none absolute left-0 top-0 h-[18px] w-2 border border-white mix-blend-difference group-focus-within:bg-white/40 data-[shape=beam]:w-0.5 data-[shape=underline]:mt-4 data-[shape=underline]:h-0.5"
      />
      <textarea
        ref={input}
        aria-label={t("ssh.title")}
        aria-keyshortcuts="Control+Tab"
        className="absolute left-0 top-0 h-[18px] w-2 resize-none overflow-hidden p-0 opacity-0"
        rows={1}
        autoCapitalize="off"
        autoComplete="off"
        spellCheck={false}
        onKeyDown={(event) => {
          event.stopPropagation();
          if (composing.current || event.nativeEvent.isComposing || event.keyCode === 229) return;
          if (event.ctrlKey && event.key === "Tab") {
            event.preventDefault();
            view.current?.closest("section")?.querySelector("button")?.focus();
            return;
          }
          if (event.shiftKey && !event.ctrlKey && !event.altKey && ["PageUp", "PageDown"].includes(event.key) && !frame.current?.altScreen) {
            event.preventDefault();
            const rows = frame.current?.rows ?? 12;
            scroll.current += event.key === "PageUp" ? rows : -rows;
            wake.current();
            return;
          }
          if (event.shiftKey && (event.key === "Insert" || (event.ctrlKey && event.key.toLowerCase() === "v"))) return;
          const data = terminalKey(event.nativeEvent, frame.current?.appCursor ?? false);
          if (data === undefined) return;
          event.preventDefault();
          write(data);
        }}
        onCompositionStart={() => { composing.current = true; }}
        onCompositionEnd={(event) => {
          composing.current = false;
          write(event.currentTarget.value || event.data);
          event.currentTarget.value = "";
        }}
        onChange={(event) => {
          if (composing.current || (event.nativeEvent as InputEvent).isComposing) return;
          write(event.currentTarget.value);
          event.currentTarget.value = "";
        }}
        onPaste={(event) => {
          event.preventDefault();
          write(event.clipboardData.getData("text/plain"), true);
        }}
      />
      <Button
        ref={bottom}
        hidden
        type="button"
        size="icon-sm"
        variant="outline"
        className="absolute bottom-2 right-3 [&[hidden]]:hidden"
        title={t("ssh.bottom")}
        aria-label={t("ssh.bottom")}
        onClick={() => {
          scroll.current = -5_000;
          wake.current();
        }}
      >
        <ArrowDownToLineIcon />
      </Button>
    </div>
  );
}
