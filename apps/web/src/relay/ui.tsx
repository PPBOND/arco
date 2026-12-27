import { useEffect, useRef, useState, type ReactNode } from "react";
import { Ellipsis, Laptop, Smartphone, Check, X } from "lucide-react";

const lang = new URLSearchParams(location.search).get("lang") || navigator.language;
export const zh = /^zh/i.test(lang);
export const t = (cn: string, en: string) => (zh ? cn : en);
document.documentElement.lang = t("zh-CN", "en");
document.title = t("Arco · 远程连接", "Arco · Remote access");

export function errorText(error: unknown) {
  const message = error instanceof Error ? error.message : String(error);
  switch (message) {
    case "Invalid or expired invitation":
      return t(
        "邀请无效或已过期，请从电脑重新复制。",
        "Invalid or expired invitation. Copy a fresh one from your computer.",
      );
    case "Already saved. Open the existing computer.":
      return t(
        "已添加这台电脑，点击下方名称即可打开。",
        "This computer is already in your list. Select it to connect.",
      );
    case "Disconnected":
      return t("已断开连接，请重新打开电脑。", "Disconnected. Open your computer to reconnect.");
    case "Connection timed out":
    case "Response timed out":
      return t("连接超时，请检查电脑是否在线。", "Timed out. Check that the computer is online.");
    case "Authentication or protected storage failed":
      return t("无法验证此设备，请在电脑上重新邀请。", "Couldn’t verify this device. Try a new invitation.");
    case "Cannot verify host or incompatible version":
    case "Unsupported relay":
      return t("无法验证电脑，请检查 Arco 版本。", "Couldn’t verify the computer. Check your Arco version.");
    case "Use the trusted HTTPS site":
      return t("请使用安全的 HTTPS 地址。", "Open the trusted HTTPS site.");
    case "Relay build unavailable":
    case "Relay worker unavailable":
      return t("连接组件加载失败，请刷新页面。", "Reload this page to restore the connection tools.");
    case "Check receipts first":
    case "delivery_unknown":
      return t("发送结果未知，请先核对记录。", "Check history before sending again.");
    case "Busy":
    case "busy":
      return t("电脑正忙，请稍后再试。", "The computer is busy. Try again shortly.");
    case "response_too_large":
      return t("内容过大，请在电脑上查看。", "This is too large to display. Review it on your computer.");
    case "unauthorized":
      return t("访问已失效，请重新配对。", "Access has expired. Pair again.");
    case "not_found":
      return t("未找到该项目或文件。", "The project or file wasn’t found.");
    case "already_answered":
      return t("这个请求已在别处处理，这次没有提交。", "This request was already handled elsewhere. Nothing was sent.");
    default:
      return t("未能完成操作，请检查电脑上的状态。", "Couldn’t complete this action. Check your computer.");
  }
}

export function Brand() {
  return (
    <span className="brand">
      <img src={new URL("./arco.png", import.meta.url).href} alt="" width="30" height="30" />
      Arco
    </span>
  );
}

export function Devices() {
  return (
    <div className="devices" aria-hidden>
      <span className="device left">
        <Laptop size={37} />
      </span>
      <span className="dots" />
      <span className="device check">
        <Check size={17} strokeWidth={3} />
      </span>
      <span className="dots" />
      <span className="device right">
        <Smartphone size={32} />
      </span>
    </div>
  );
}

export function More({ children }: { children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [open, show] = useState(false);
  useEffect(() => {
    if (!open) return;
    const hide = (e: PointerEvent) => {
      if (!ref.current?.contains(e.target as Node)) show(false);
    };
    document.addEventListener("pointerdown", hide);
    return () => document.removeEventListener("pointerdown", hide);
  }, [open]);
  return (
    <div
      className="more"
      ref={ref}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          show(false);
          ref.current?.querySelector("button")?.focus();
        }
      }}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) show(false);
      }}
    >
      <button
        className="icon"
        aria-label={t("更多操作", "More actions")}
        aria-expanded={open}
        onClick={() => show(!open)}
      >
        <Ellipsis />
      </button>
      {open && (
        <div className="menu" onClick={() => show(false)}>
          {children}
        </div>
      )}
    </div>
  );
}

export function Dialog({ title, close, children }: { title: string; close(): void; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    ref.current?.showModal();
  }, []);
  return (
    <dialog aria-label={title} ref={ref} onCancel={close}>
      <header>
        <h2>{title}</h2>
        <button className="icon" onClick={close} aria-label={t("关闭", "Close")}>
          <X />
        </button>
      </header>
      {children}
    </dialog>
  );
}
