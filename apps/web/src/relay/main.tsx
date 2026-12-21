import { createRoot } from "react-dom/client";
import { useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  Clipboard,
  ChevronRight,
  Laptop,
  LockKeyhole,
  Pencil,
  ShieldCheck,
  Trash2,
  X,
} from "lucide-react";
import { Client, type Host } from "./client";
import type { ThreadStream } from "./stream";
import type { Project } from "../api/bindings/Project";
import type { ServerEvent } from "../api/bindings/ServerEvent";
import { Brand, Devices, Dialog, More, errorText, t } from "./ui";
import { Workspace } from "./workspace";
import "@fontsource-variable/inter";
import "./style.css";

const demo = import.meta.env.DEV && new URLSearchParams(location.search).get("demo");
const client = demo ? (await import("./demo")).demoClient(demo) : new Client();
const boot = window as Window & { arcoInvitation?: string; takeArcoInvitation?: (raw: string) => void };

function Computers() {
  const [hosts, setHosts] = useState<Host[]>([]);
  const [rename, setRename] = useState<Host>();
  const input = useRef<HTMLInputElement>(null);
  const [ready, setReady] = useState(false);
  const [offer, setOffer] = useState("");
  const [origin, setOrigin] = useState("");
  const [fingerprint, setFingerprint] = useState("");
  const [remember, setRemember] = useState(false);
  const [status, setStatus] = useState("");
  const [host, setHost] = useState("");
  const [projects, setProjects] = useState<Project[]>();
  const [pulse, setPulse] = useState(0);
  const [busy, setBusy] = useState(false);
  const stream = useRef<ThreadStream | null>(null);
  function reset() {
    setOffer("");
    setHost("");
    setOrigin("");
    setRemember(false);
    setFingerprint("");
    setBusy(false);
    setStatus("");
    client.switch("close");
  }
  function inspect(text: string) {
    setOffer("");
    setRemember(false);
    setBusy(true);
    setStatus("");
    client.switch("inspect", { offer: text });
  }
  useEffect(() => {
    client.notify = (type, value) => {
      switch (type) {
        case "storage":
          setStatus(t("当前浏览器只能临时连接。", "Only temporary connections are available."));
          break;
        case "renameFailed":
          setStatus(t("名称保存失败。", "Couldn’t save name."));
          break;
        case "hosts":
          setHosts(value as Host[]);
          break;
        case "ready":
          setReady(true);
          boot.takeArcoInvitation = (raw) => {
            if (client.connected) {
              setStatus(t("请先断开连接，再打开邀请。", "Disconnect before opening a new invitation."));
              return;
            }
            setOrigin("");
            setFingerprint("");
            inspect(raw);
          };
          if (boot.arcoInvitation) {
            inspect(boot.arcoInvitation);
            delete boot.arcoInvitation;
          }
          break;
        case "origin":
          setOrigin(String(value));
          setBusy(false);
          break;
        case "compare":
          setFingerprint(String(value));
          break;
        case "online":
          setProjects(undefined);
          setHost(String(value) || t("已连接", "Connected"));
          setBusy(false);
          setStatus("");
          break;
        case "event": {
          const event = value as ServerEvent;
          if (event.event === "thread.event") stream.current?.push(event.data);
          if (event.event === "projects.updated") setProjects(event.data.projects);
          if (event.event === "app.resync") {
            setProjects(undefined);
            void stream.current?.reopen();
            setPulse((p) => p + 1);
          }
          break;
        }
        case "failure":
          setHost("");
          setOrigin("");
          setFingerprint("");
          setBusy(false);
          setStatus(errorText(value));
      }
    };
    client.start();
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) setOffer("");
      if (client.connected) void client.rpc("app.presence", { visible: !document.hidden }).catch(() => {});
    });
  }, []);

  const label = (h: Host) =>
    h.name || (h.locked ? t("无法解锁", "Locked") : h.origin.replace(/^https:\/\//, ""));
  function acceptText(text: string) {
    const value = text.trim();
    const raw =
      value.startsWith("https://") && value.includes("#ARCO1.") ? value.slice(value.indexOf("#") + 1) : value;
    setOffer(raw);
    if (raw && ready && !busy) inspect(raw);
  }
  async function paste() {
    const epoch = client.epoch;
    try {
      const text = await navigator.clipboard.readText();
      if (epoch === client.epoch && text.trim()) return acceptText(text);
    } catch {
      /* The native paste command still works if permission was denied. */
    }
    if (epoch === client.epoch) {
      input.current?.focus();
      setStatus(t("请直接粘贴到邀请框。", "Paste directly in the invitation field."));
    }
  }
  if (host)
    return (
      <Workspace
        key={client.epoch}
        projectUpdate={projects}
        resync={pulse}
        host={host}
        client={client}
        stream={stream}
        leave={reset}
        demo={demo === "chat" || demo === "questions" || demo === "suggestion"}
      />
    );

  const address = origin.replace(/^https:\/\//, "");
  return (
    <main className="welcome">
      <header className="mast">
        <Brand />
        <span>
          <LockKeyhole size={14} />
          {t("端到端加密", "End-to-end encrypted")}
        </span>
      </header>
      <div className={"landing" + (hosts.length && !origin ? " returning" : "")}>
        {origin ? (
          <section className="pair">
            <button className="icon exit" onClick={reset} aria-label={t("取消", "Cancel")}>
              <X />
            </button>
            <div className="symbol">
              <ShieldCheck size={33} />
            </div>
            <h1>
              {fingerprint
                ? t("在电脑上确认", "Confirm on your computer")
                : t("连接这台电脑？", "Connect to this computer?")}
            </h1>
            <p>
              {fingerprint
                ? t(
                    "核对两端的数字和字母，完全一致再允许。",
                    "Only approve if both screens show the same code.",
                  )
                : t("确认这是发出邀请的电脑所用的地址。", "Check that your invitation uses this address.")}
            </p>
            <strong className="address">{address}</strong>
            {fingerprint ? (
              <>
                <div aria-live="polite" className="fingerprint">
                  {fingerprint.split(" ").map((s, i) => (
                    <code key={i}>{s}</code>
                  ))}
                </div>
                <p className="progress">{t("等待电脑确认…", "Waiting for approval…")}</p>
              </>
            ) : (
              <>
                <label className="remember">
                  <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
                  {t("记住这台电脑", "Remember this computer")}
                </label>
                <small>
                  {remember
                    ? t(
                        "仅在私人浏览器中使用，本站可以访问保存的密钥。",
                        "Only on a private browser. This site can access saved keys.",
                      )
                    : t("临时连接，刷新页面后需重新配对。", "Temporary access ends on reload.")}
                </small>
                <button
                  className="primary"
                  disabled={busy}
                  onClick={() => {
                    setBusy(true);
                    client.switch("pair", { remember });
                  }}
                >
                  {busy ? t("正在连接…", "Connecting…") : t("连接", "Connect")}
                  <ArrowRight />
                </button>
              </>
            )}
          </section>
        ) : (
          <>
            {!hosts.length && <Devices />}
            <h1>
              {hosts.length ? t("我的电脑", "My computers") : t("连接你的电脑", "Connect your computer")}
            </h1>
            {hosts.length > 0 && (
              <div className="computers">
                {hosts.map((h) => (
                  <div className="computer" key={h.id}>
                    <button
                      className="row"
                      disabled={busy || h.locked}
                      onClick={() => {
                        setBusy(true);
                        setStatus("");
                        client.switch("open", { id: h.id });
                      }}
                    >
                      <span className="tile">
                        <Laptop />
                      </span>
                      <span>
                        <strong>{label(h)}</strong>
                        <small>
                          {h.pending
                            ? t("等待配对 · 点击重试", "Pending · Retry")
                            : h.temporary
                              ? t("临时连接", "Temporary")
                              : h.locked
                                ? t("重新配对", "Pair again")
                                : h.name
                                  ? h.origin.replace(/^https:\/\//, "")
                                  : h.id.slice(0, 8)}
                        </small>
                      </span>
                      <ChevronRight className="trail" />
                    </button>
                    <More>
                      {!h.locked && (
                        <button onClick={() => setRename(h)}>
                          <Pencil />
                          {t("重命名", "Rename")}
                        </button>
                      )}
                      <button
                        className="danger"
                        disabled={busy}
                        onClick={() => {
                          if (
                            confirm(
                              t(
                                "从此浏览器移除这台电脑？电脑上的授权会保留。",
                                "Forget on this browser? Access remains authorized on the host.",
                              ),
                            )
                          )
                            client.switch("forget", { id: h.id });
                        }}
                      >
                        <Trash2 />
                        {t("从浏览器移除", "Forget locally")}
                      </button>
                    </More>
                  </div>
                ))}
              </div>
            )}
            {hosts.length > 0 && <h2>{t("添加设备", "Add device")}</h2>}
            <p>
              {t("在 Windows 版 Arco 中打开 ", "In Arco for Windows, open ")}
              <span className="route">{t("设置 → 远程访问 → 添加设备", "Settings → Remote access → Add device")}</span>
              {t("，复制邀请。", " and copy an invitation.")}
            </p>
            <form
              className="invite"
              onSubmit={(e) => {
                e.preventDefault();
                if (offer.trim()) acceptText(offer);
                else void paste();
              }}
            >
              <input
                aria-label={t("连接邀请", "Invitation")}
                type="password"
                placeholder={t("在这里粘贴邀请", "Paste your invitation here")}
                ref={input}
                disabled={!ready || busy}
                value={offer}
                autoComplete="off"
                spellCheck={false}
                maxLength={2049}
                onPaste={(e) => {
                  e.preventDefault();
                  acceptText(e.clipboardData.getData("text"));
                }}
                onChange={(e) => {
                  const raw = e.target.value;
                  if (raw.length > 40) acceptText(raw);
                  else setOffer(raw);
                }}
              />
              <button className="primary" disabled={busy || !ready}>
                {offer ? <ArrowRight /> : <Clipboard />}
                {offer ? t("继续", "Next") : t("粘贴", "Paste")}
              </button>
            </form>
            {busy ? (
              <button className="ghost" onClick={reset}>
                {t("正在连接 · 取消", "Connecting · Cancel")}
              </button>
            ) : (
              <small>
                {t("邀请仅使用一次，请勿转发。", "Invitations are private and can only be used once.")}
              </small>
            )}
          </>
        )}
        {status && <p role="alert">{status}</p>}
      </div>
      {rename && (
        <Dialog title={t("重命名电脑", "Rename computer")} close={() => setRename(undefined)}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const name = String(new FormData(e.currentTarget).get("name")).trim();
              if (name) {
                client.rename(rename.id, name);
                setRename(undefined);
              }
            }}
          >
            <input
              name="name"
              aria-label={t("电脑名称", "Computer name")}
              autoFocus
              required
              maxLength={64}
              defaultValue={label(rename)}
            />
            <button className="primary">{t("保存", "Save")}</button>
          </form>
        </Dialog>
      )}
    </main>
  );
}

createRoot(document.getElementById("root")!).render(<Computers />);
