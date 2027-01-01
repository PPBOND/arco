import {
  BellIcon,
  BotIcon,
  BroadcastIcon,
  ChevronDownIcon,
  CircleCheckIcon,
  DownloadIcon,
  ExternalLinkIcon,
  GlobeIcon,
  InfoIcon,
  MessageSquareIcon,
  MicIcon,
  MonitorIcon,
  MoonIcon,
  PaletteIcon,
  RefreshCwIcon,
  SettingsIcon,
  SmartphoneIcon,
  SquareTerminalIcon,
  SunIcon,
  Trash2Icon,
} from "~/components/icons";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";
import { client } from "~/api/client";
import type {
  BadgeClearMode,
  BadgeScope,
  NotificationMode,
  NotificationSettings,
  Pairing,
  ThreadSendMode,
  VoiceSettings,
} from "~/api/types";
import type { RemoteSetParams } from "~/api/bindings/RemoteSetParams";
import type { TailscaleStatus } from "~/api/bindings/TailscaleStatus";
import { htmlLangTag, LOCALE_LABELS, LOCALES, useT } from "~/i18n";
import { relativeTime } from "~/lib/format";
import {
  hasPopup,
  hasSound,
  playNotificationChime,
  resolvedNotificationSettings,
  unlockNotificationAudio,
} from "~/lib/notifications";
import { cn, copyText } from "~/lib/utils";
import {
  type BypassMemoryScope,
  type ChatWidth,
  type FontScale,
  type FontStyle,
  type LanguagePref,
  type SidebarOrder,
  type ThemePref,
  type UsageDisplay,
  fontScaleForSize,
  MAX_CHAT_FONT_SIZE,
  MIN_CHAT_FONT_SIZE,
  setBypassMemoryScope,
  setChatFontSize,
  setChatWidth,
  setCodeWrap,
  setComposerShowContext,
  setComposerShowLimits,
  setFontMono,
  setFontSans,
  setFontScale,
  setFontStyle,
  setHideDisabledAgentHistory,
  setLanguage,
  setPaperGrain,
  setRunningSendMode,
  setSidebarActivityDays,
  setSidebarOrder,
  setTheme,
  setUsageDisplay,
  usePrefs,
} from "~/state/prefs";
import { type SettingsSection, actions, useReadOnlyHost, useStore } from "~/state/store";
import { errorMessage, toast } from "~/state/toast";
import { AgentsSection } from "./AgentsSection";
import { HarnessSection } from "./HarnessSection";
import { Group, Row, SectionTitle, SubTitle, useSettings } from "./parts";
import { voiceModelDescription, voiceModelLabel } from "../chat/VoiceButton";
import { Markdown } from "../chat/Markdown";
import { QrCodeSvg } from "../QrCode";
import { MobileSidebarButton } from "../Shell";
import { ThemeGallery } from "./ThemeStudio";
import { FontPicker } from "./FontPicker";
import { useNow } from "../hooks";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogPopup,
  DialogTitle,
  Menu,
  MenuPopup,
  MenuRadioGroup,
  MenuRadioItem,
  MenuTrigger,
} from "../ui/overlay";
import { Badge, Input, Label, Spinner, Switch, Textarea } from "../ui/primitives";
import { Segmented } from "../ui/segmented";

const SECTIONS: { id: SettingsSection; icon: typeof BotIcon }[] = [
  { id: "general", icon: SettingsIcon },
  { id: "threads", icon: MessageSquareIcon },
  { id: "appearance", icon: PaletteIcon },
  { id: "notifications", icon: BellIcon },
  { id: "agents", icon: BotIcon },
  { id: "harnesses", icon: SquareTerminalIcon },
  { id: "voice", icon: MicIcon },
  { id: "remote", icon: BroadcastIcon },
  { id: "about", icon: InfoIcon },
];

export function SettingsView({ section, item }: { section: SettingsSection; item?: string }) {
  const t = useT();
  const updateAvailable = useStore((s) => !!s.updateCheck?.available);
  useEffect(() => {
    if (section !== "appearance" && section !== "about") {
      void actions.ensureSettings().catch((error) => toast.error(errorMessage(error)));
    }
  }, [section]);
  const nav = useRef<HTMLElement>(null);
  useEffect(() => {
    // In a narrow window the sections are a row that scrolls, and the open one can be out of view.
    nav.current?.querySelector("[aria-current]")?.scrollIntoView({ block: "nearest", inline: "center" });
  }, [section]);
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <header className="flex h-(--workspace-topbar-height) shrink-0 items-center gap-2 px-(--workspace-gutter)">
        <MobileSidebarButton />
        <h1 className="text-sm font-medium">{t("settings.title")}</h1>
      </header>
      <div className="flex min-h-0 flex-1 flex-col md:flex-row">
        <nav ref={nav} className="flex shrink-0 gap-1 overflow-x-auto border-b px-(--workspace-gutter) pb-2 [scrollbar-width:none] md:w-52 md:flex-col md:border-b-0 md:px-3 md:pb-0">
          {SECTIONS.map(({ id, icon: Icon }) => (
            <button
              key={id}
              type="button"
              aria-current={section === id ? "page" : undefined}
              onClick={() => {
                if (section !== id || item) actions.navigate({ view: "settings", section: id }, true);
              }}
              className={cn(
                "flex h-8 shrink-0 items-center gap-2.5 rounded-md px-2.5 text-sm font-medium text-foreground/80 hover:bg-accent hover:text-foreground",
                section === id && "bg-accent text-foreground",
              )}
            >
              <Icon className="size-4 text-muted-foreground" />
              <span className="truncate">{t(id === "harnesses" ? "harness.title" : `settings.${id}`)}</span>
              {id === "about" && updateAvailable ? (
                <span className="ms-auto size-2 shrink-0 rounded-full bg-primary" />
              ) : null}
            </button>
          ))}
        </nav>
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className="mx-auto w-full max-w-2xl px-(--workspace-gutter) pt-2 pb-16 md:pt-0">
            {section === "general" ? <GeneralSection /> : null}
            {section === "threads" ? <ThreadsSection /> : null}
            {section === "appearance" ? <AppearanceSection /> : null}
            {section === "notifications" ? <NotificationsSection /> : null}
            {section === "agents" ? <AgentsSection item={item} /> : null}
            {section === "harnesses" ? <HarnessSection item={item} /> : null}
            {section === "voice" ? <VoiceSection /> : null}
            {section === "remote" ? <RemoteSection /> : null}
            {section === "about" ? <AboutSection /> : null}
          </div>
        </div>
      </div>
    </div>
  );
}

function countdown(ms: number) {
  const seconds = Math.max(0, Math.round(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

function formatMb(bytes: number) {
  return `${Math.max(1, Math.round(bytes / (1024 * 1024)))} MB`;
}

function VoiceSection() {
  const t = useT();
  const voice = useStore((s) => s.voice);
  const progress = useStore((s) => s.voiceProgress);
  const { settings, update } = useSettings();
  const readOnly = useReadOnlyHost();
  const [pendingModel, setPendingModel] = useState<string | null>(null);
  const editable = !readOnly && !!settings;

  useEffect(() => {
    void actions.refreshVoice();
  }, []);

  const installing = !!voice?.installing || (!!progress && !progress.done);
  const percent = progress && progress.totalBytes > 0 ? Math.min(100, Math.round((progress.downloadedBytes / progress.totalBytes) * 100)) : 0;

  const saveVoice = async (patch: Partial<VoiceSettings>) => {
    if (await update({ voice: patch })) await actions.refreshVoice();
  };
  const optional = (value: string) => value.trim() || null;

  const models = voice?.models ?? [];
  const busy = readOnly || installing;

  return (
    <section className="flex flex-col gap-6">
      <div>
        <SectionTitle title={t("settings.voice")} action={voice?.mode === "endpoint" ? <Badge variant="info">{t("voice.endpointActive")}</Badge> : undefined} />
        {readOnly ? <p className="mb-3 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
        <SubTitle first>{t("voice.models")}</SubTitle>
        <Group>
          {models.length === 0 ? (
            <Row label={<span className="text-muted-foreground">{voice ? voice.modelName : t("common.loading")}</span>} />
          ) : null}
          {models.map((model) => {
            const pending = installing && (pendingModel ?? voice?.activeModelId) === model.id;
            return (
              <Row
                key={model.id}
                label={
                  <span className="flex flex-wrap items-center gap-2">
                    <span>{voiceModelLabel(t, model)}</span>
                    {model.installed && model.active ? (
                      <Badge variant="success">{t("voice.active")}</Badge>
                    ) : model.installed ? (
                      <Badge variant="secondary">{t("voice.installed")}</Badge>
                    ) : (
                      <Badge variant="outline">{t("voice.notInstalled")}</Badge>
                    )}
                  </span>
                }
                hint={
                  model.installed
                    ? `${voiceModelDescription(t, model)} · ${t("voice.diskUsage", { size: formatMb(model.installedBytes) })}`
                    : voiceModelDescription(t, model)
                }
              >
                {pending ? (
                  <Button size="sm" disabled>
                    <Spinner className="size-3.5" />
                    {percent}%
                  </Button>
                ) : model.installed ? (
                  <>
                    {model.active ? null : (
                      <Button size="sm" variant="outline" disabled={busy} onClick={() => void actions.useVoiceModel(model.id)}>
                        {t("voice.use")}
                      </Button>
                    )}
                    <Button size="sm" variant="destructive-outline" disabled={busy} onClick={() => void actions.uninstallVoice(model.id)}>
                      <Trash2Icon />
                      {t("voice.uninstall")}
                    </Button>
                  </>
                ) : (
                  <Button
                    size="sm"
                    variant={model.active ? "default" : "outline"}
                    disabled={busy || voice?.supported === false}
                    onClick={() => {
                      setPendingModel(model.id);
                      void actions.installVoice(model.id).finally(() => setPendingModel(null));
                    }}
                  >
                    <DownloadIcon />
                    {t("voice.download")}
                  </Button>
                )}
              </Row>
            );
          })}
          {installing ? (
            <div className="flex flex-col gap-1.5 px-4 py-3">
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
                <div className="h-full bg-primary transition-[width]" style={{ width: `${percent}%` }} />
              </div>
              <div className="flex items-center justify-between text-xs tabular-nums text-muted-foreground">
                <span>{t(progress?.stage.startsWith("extracting") ? "voice.extracting" : "voice.downloading")}</span>
                <span>
                  {progress?.totalBytes ? `${formatMb(progress.downloadedBytes)} / ${formatMb(progress.totalBytes)}` : `${percent}%`}
                </span>
              </div>
            </div>
          ) : null}
          {voice?.error ? <div className="px-4 py-2.5 text-xs text-destructive-foreground">{voice.error}</div> : null}
        </Group>
      </div>
      <div>
        <SubTitle first>{t("voice.recognition")}</SubTitle>
        <Group>
          {voice?.languageHint ? (
            <Row label={t("voice.language")} labelId="voice-language">
              <VoiceLanguageSelect value={settings?.voice.language ?? null} disabled={!editable} onChange={(language) => void saveVoice({ language })} />
            </Row>
          ) : null}
          <Row label={t("voice.developerTerms")} hint={t("voice.developerTermsHint")}>
            <Switch
              checked={settings?.voice.developerTerms ?? true}
              disabled={!editable}
              aria-label={t("voice.developerTerms")}
              onCheckedChange={(developerTerms) => void saveVoice({ developerTerms })}
            />
          </Row>
          <Row label={t("voice.removeFillers")} hint={t("voice.removeFillersHint")}>
            <Switch
              checked={settings?.voice.removeFillers ?? false}
              disabled={!editable}
              aria-label={t("voice.removeFillers")}
              onCheckedChange={(removeFillers) => void saveVoice({ removeFillers })}
            />
          </Row>
        </Group>
      </div>
      <div>
        <SubTitle first>{t("voice.terms")}</SubTitle>
        <Group>
          <Field hint={t("voice.termsHint")}>
            <CommitText
              multiline
              rows={5}
              label={t("voice.terms")}
              value={(settings?.voice.terms ?? []).join("\n")}
              disabled={!editable}
              placeholder={"Tailscale\n克劳德 = Claude"}
              onCommit={(text) => void saveVoice({ terms: text.split("\n").map((line) => line.trim()).filter(Boolean) })}
            />
          </Field>
        </Group>
      </div>
      <div>
        <SubTitle first>{t("voice.cleanup")}</SubTitle>
        <Group>
          <Field label={t("voice.cleanupUrl")} hint={t("voice.cleanupUrlHint")}>
            <CommitText
              label={t("voice.cleanupUrl")}
              value={settings?.voice.cleanupUrl ?? ""}
              disabled={!editable}
              placeholder="http://127.0.0.1:11434/v1/chat/completions"
              onCommit={(value) => void saveVoice({ cleanupUrl: optional(value) })}
            />
          </Field>
          <Field label={t("voice.modelName")}>
            <CommitText
              label={t("voice.modelName")}
              value={settings?.voice.cleanupModel ?? ""}
              disabled={!editable}
              placeholder="qwen2.5:3b"
              onCommit={(value) => void saveVoice({ cleanupModel: optional(value) })}
            />
          </Field>
          <Field label={t("voice.cleanupInstructions")}>
            <CommitText
              multiline
              rows={2}
              label={t("voice.cleanupInstructions")}
              prose
              value={settings?.voice.cleanupInstructions ?? ""}
              disabled={!editable}
              placeholder={t("voice.cleanupInstructionsPlaceholder")}
              onCommit={(value) => void saveVoice({ cleanupInstructions: optional(value) })}
            />
          </Field>
        </Group>
      </div>
      <div>
        <SubTitle first>{t("voice.endpointSection")}</SubTitle>
        <Group>
          <Field label={t("voice.endpointUrl")} hint={t("voice.endpointUrlHint")}>
            <CommitText
              label={t("voice.endpointUrl")}
              value={settings?.voice.endpointUrl ?? ""}
              disabled={!editable}
              placeholder="http://127.0.0.1:8080/v1/audio/transcriptions"
              onCommit={(value) => void saveVoice({ endpointUrl: optional(value) })}
            />
          </Field>
          <Field label={t("voice.modelName")}>
            <CommitText
              label={t("voice.modelName")}
              value={settings?.voice.endpointModel ?? ""}
              disabled={!editable}
              placeholder="whisper-1"
              onCommit={(value) => void saveVoice({ endpointModel: optional(value) })}
            />
          </Field>
        </Group>
      </div>
    </section>
  );
}

const VOICE_LANGUAGES = ["zh", "en", "ja", "ko", "yue"] as const;
const VOICE_LANGUAGE_NAMES: Record<(typeof VOICE_LANGUAGES)[number], string> = {
  zh: "中文",
  en: "English",
  ja: "日本語",
  ko: "한국어",
  yue: "粵語",
};

function VoiceLanguageSelect({ value, disabled, onChange }: { value: string | null; disabled: boolean; onChange: (value: string | null) => void }) {
  const t = useT();
  const current = (VOICE_LANGUAGES as readonly string[]).includes(value ?? "") ? (value as (typeof VOICE_LANGUAGES)[number]) : null;
  return (
    <Menu>
      <MenuTrigger disabled={disabled} aria-labelledby="voice-language" render={<Button size="sm" variant="outline" className="min-w-32 justify-between" />}>
        <span className="truncate">{current ? VOICE_LANGUAGE_NAMES[current] : t("voice.languageAuto")}</span>
        <ChevronDownIcon className="size-3.5 opacity-70" />
      </MenuTrigger>
      <MenuPopup align="end" className="w-40">
        <MenuRadioGroup value={current ?? "auto"} onValueChange={(next: string) => onChange(next === "auto" ? null : next)}>
          <MenuRadioItem value="auto">{t("voice.languageAuto")}</MenuRadioItem>
          {VOICE_LANGUAGES.map((id) => (
            <MenuRadioItem key={id} value={id}>
              {VOICE_LANGUAGE_NAMES[id]}
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
      </MenuPopup>
    </Menu>
  );
}

function Field({ label, hint, children }: { label?: string; hint?: string; children: ReactNode }) {
  return (
    <div className="flex flex-col gap-1.5 px-4 py-3">
      {label ? <Label>{label}</Label> : null}
      {children}
      {hint ? <span className="text-xs text-muted-foreground">{hint}</span> : null}
    </div>
  );
}

/** A text setting that saves when it loses focus. */
function CommitText({
  label,
  value,
  disabled,
  placeholder,
  multiline,
  prose,
  rows,
  onCommit,
}: {
  label: string;
  value: string;
  disabled: boolean;
  placeholder: string;
  multiline?: boolean;
  prose?: boolean;
  rows?: number;
  onCommit: (value: string) => void;
}) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    if (draft !== value) onCommit(draft);
  };
  const shared = {
    value: draft,
    disabled,
    placeholder,
    "aria-label": label,
    onBlur: commit,
    className: prose ? undefined : "font-mono text-xs sm:text-xs",
  };
  return multiline ? (
    <Textarea {...shared} rows={rows} onChange={(event) => setDraft(event.target.value)} />
  ) : (
    <Input {...shared} onChange={(event) => setDraft(event.target.value)} onKeyDown={(event) => event.key === "Enter" && !event.nativeEvent.isComposing && event.currentTarget.blur()} />
  );
}

function RemoteResumeSetting({ error, relay }: { error: string | null; relay: boolean }) {
  const t = useT();
  const { settings, update } = useSettings();
  const [pending, setPending] = useState<boolean | null>(null);
  const label = t("settings.remoteResume");
  return (
    <Row
      label={label}
      hint={<>
        {t("settings.remoteResumeHint")}
        {error ? <span role="alert" className="mt-0.5 block text-destructive-foreground">{t("settings.remoteResumeFailed", { error })}</span> : null}
      </>}
    >
      <Switch
        aria-label={label}
        checked={pending ?? (relay ? settings?.relayResume : undefined) ?? settings?.remoteResume ?? false}
        disabled={!settings || pending !== null}
        onCheckedChange={(remoteResume) => {
          setPending(remoteResume);
          void update(relay ? { relayResume: remoteResume } : { remoteResume }).finally(() => setPending(null));
        }}
      />
    </Row>
  );
}

function PairingDetails({ pairing }: { pairing: Pairing }) {
  const t = useT();
  const now = useNow(1000);
  return (
    <Group>
      <div className="flex flex-col items-center gap-5 px-4 py-5 sm:flex-row sm:items-start">
        {pairing.expiresAt > now ? <>
          {pairing.url ? <QrCodeSvg value={pairing.url} size={148} margin={4} /> : null}
          <div className="flex min-w-0 flex-col items-center gap-2 sm:items-start">
            <div className="font-mono text-3xl font-semibold tracking-[0.2em] tabular-nums">{pairing.code}</div>
            <p className="text-center text-xs text-muted-foreground sm:text-left">
              {t("settings.pairHint", { time: countdown(pairing.expiresAt - now) })}
            </p>
            {pairing.url ? <Button size="sm" variant="outline" onClick={() => {
              void copyText(pairing.url!).then((ok) => ok && toast.success(t("common.copied")));
            }}>{t("settings.remoteCopyLink")}</Button> : null}
          </div>
        </> : <p className="text-sm text-muted-foreground">{t("settings.pairExpired")}</p>}
      </div>
    </Group>
  );
}

function PairedDevice({ device }: { device: import("~/api/bindings/RemoteDevice").RemoteDevice }) {
  const t = useT();
  const [confirm, setConfirm] = useState(false);
  const [busy, setBusy] = useState(false);
  const platform = device.platform;
  const os = platform === "ios" ? "iOS" : platform === "android" ? "Android" : platform === "windows" ? "Windows" : "";
  const Icon = platform === "windows" ? MonitorIcon : platform === "web" ? GlobeIcon :
    os || platform === "mobile" ? SmartphoneIcon : BroadcastIcon;
  const code = device.id.startsWith("relay:") ? device.id.slice(6, 12) : "";
  const generated = code && device.name === "Relay " + code;
  const name = generated ? device.model || os || device.name : device.name;
  const tag = generated && name !== device.name ? code : "";
  const time = device.lastSeenAt ? t("settings.lastSeen", { time: relativeTime(device.lastSeenAt, t) }) : t("settings.neverSeen");
  const detail = [os !== name && os, device.model !== name && device.model, time].filter(Boolean).join(" · ");
  const revoke = async () => {
    setBusy(true);
    try {
      const remote = await client().request("remote.revokeDevice", { deviceId: device.id });
      useStore.setState({ remote });
    } catch (error) {
      toast.error(errorMessage(error));
    } finally {
      setBusy(false);
      setConfirm(false);
    }
  };
  return (
    <div className="flex items-center gap-3 px-4 py-3">
      <span className={cn("grid size-10 shrink-0 place-items-center rounded-xl",
        platform === "android" ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400" :
        platform === "ios" ? "bg-violet-500/10 text-violet-600 dark:text-violet-400" :
        platform === "windows" ? "bg-blue-500/10 text-blue-600 dark:text-blue-400" : "bg-muted text-muted-foreground")}>
        <Icon className="size-5" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 text-sm font-medium">
          <span className="truncate" title={name}>{name}</span>
          {tag && <span className="font-mono text-xs text-muted-foreground">{tag}</span>}
          {device.current && <Badge variant="info">{t("settings.thisDevice")}</Badge>}
        </div>
        <div className="mt-0.5 text-xs break-words text-muted-foreground">{detail}</div>
      </div>
      <Button size="xs" variant="ghost-muted" onClick={() => setConfirm(true)}>{t("settings.revoke")}</Button>
      <Dialog open={confirm} onOpenChange={setConfirm}>
        <DialogPopup className="max-w-sm">
          <div className="flex flex-col gap-4 p-5">
            <DialogTitle>{t("settings.revoke")}</DialogTitle>
            <DialogDescription className="break-words">{[name, tag, detail].filter(Boolean).join(" · ")}</DialogDescription>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setConfirm(false)}>{t("common.cancel")}</Button>
              <Button variant="destructive" disabled={busy} onClick={() => void revoke()}>{t("settings.revoke")}</Button>
            </div>
          </div>
        </DialogPopup>
      </Dialog>
    </div>
  );
}

function RemoteSection() {
  const t = useT();
  const remote = useStore((s) => s.remote);
  const app = useStore((s) => s.app);
  const readOnly = useReadOnlyHost();
  const [stopping, setStopping] = useState(false);
  const [pairing, setPairing] = useState<Pairing | null>(null);
  const [externalUrl, setExternalUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestedPairing = useRef(false);

  const refresh = () => {
    setError(null);
    setBusy(true);
    client()
      .request("remote.status", {})
      .then((status) => useStore.setState({ remote: status }))
      .catch((failure) => setError(errorMessage(failure)))
      .finally(() => setBusy(false));
  };
  useEffect(refresh, []);

  const set = (params: RemoteSetParams) => {
    setError(null);
    setBusy(true);
    client()
      .request("remote.set", params)
      .then((status) => {
        useStore.setState({ remote: status });
        if (!status.enabled) setPairing(null);
      })
      .catch((failure) => setError(errorMessage(failure)))
      .finally(() => setBusy(false));
  };

  const stop = () => {
    setStopping(false);
    set({ enabled: false, tailscaleServe: false, lan: false });
  };

  const createPairing = () => {
    setError(null);
    setBusy(true);
    client()
      .request("remote.createPairing", {})
      .then((result) => {
        useStore.setState((state) => ({
          remote: state.remote && { ...state.remote, pairingExpiresAt: result.expiresAt },
        }));
        setPairing(result);
      })
      .catch((failure) => setError(errorMessage(failure)))
      .finally(() => setBusy(false));
  };

  const address = remote?.externalUrl ?? remote?.tailscale.serveUrl ?? remote?.lanUrl;
  const tailscaleSetup = !!remote && !readOnly && !address && !remote.tailscale.statusError && !tailscaleReady(remote.tailscale);
  useEffect(() => {
    if (!tailscaleSetup) return;
    const recheck = () => {
      void client()
        .request("remote.status", {})
        .then((status) => useStore.setState({ remote: status }))
        .catch(() => undefined);
    };
    window.addEventListener("focus", recheck);
    return () => window.removeEventListener("focus", recheck);
  }, [tailscaleSetup]);
  useEffect(() => {
    if (address && !readOnly && !requestedPairing.current && new URLSearchParams(location.search).get("pairing") === "1") {
      requestedPairing.current = true;
      createPairing();
    }
  }, [address, readOnly]);

  if (!remote) return error ? (
    <div className="flex items-center justify-between gap-3">
      <p role="alert" className="text-sm text-destructive-foreground">{error}</p>
      <Button size="sm" variant="outline" onClick={refresh}>{t("common.retry")}</Button>
    </div>
  ) : <Spinner className="mx-auto my-10 block text-muted-foreground" />;
  const tailscale = remote.tailscale;
  const visiblePairing = pairing && pairing.expiresAt === remote.pairingExpiresAt ? pairing : null;
  return (
    <section className="flex flex-col gap-6">
      {!readOnly ? <div>
        <SectionTitle title={t("settings.remote")} />
        {error ? <p role="alert" className="mb-3 rounded-lg border border-destructive/30 bg-error-surface px-3 py-2 text-sm text-destructive-foreground">{error}</p> : null}
        <Group>
          {remote.enabled ? <Row
            label={t("settings.remoteActive")}
            hint={address ? <>
              <span className="break-all font-mono">{address}</span>
              {remote.lanUrl ? <span className="mt-0.5 block text-warning-foreground">{t("settings.lanActiveHint")}</span> : null}
            </> : t("settings.tailscaleStopped")}
          >
            <Button size="sm" variant="outline" disabled={busy} onClick={() => app?.remoteClient ? setStopping(true) : stop()}>
              {t("settings.remoteStop")}
            </Button>
          </Row> : null}
          {!address ? <Row
            label={t("settings.tailscale")}
            hint={tailscale.statusError ?? t("settings.remoteEnableHint")}
          >
            <Badge variant={!tailscale.installed ? "error" : tailscale.running ? "success" : "warning"}>
              {tailscale.statusError ? t("settings.tailscaleStatusError") : !tailscale.installed ? t("settings.tailscaleMissing") : tailscale.running ? t("settings.tailscaleRunning") : t("settings.tailscaleStopped")}
            </Badge>
            {tailscale.running ? <Button size="sm" variant="outline" disabled={busy} onClick={() => set({ enabled: true, tailscaleServe: true, lan: false })}>
              {t("settings.tailscaleServe")}
            </Button> : <Button size="sm" variant="outline" disabled={busy} onClick={refresh}>
              {t("settings.remoteRefresh")}
            </Button>}
          </Row> : null}
          {tailscaleSetup ? <TailscaleSetup tailscale={tailscale} /> : null}
          {!address ? <Row label={t("settings.lan")} hint={t("settings.lanHint")}>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => set({ enabled: true, tailscaleServe: false, lan: true })}>
              {t("settings.remoteStart")}
            </Button>
          </Row> : null}
          {!address ? <form className="grid gap-3 px-4 py-3" onSubmit={(event) => {
            event.preventDefault();
            if (!busy && externalUrl.trim()) set({ enabled: true, tailscaleServe: false, lan: false, externalUrl: externalUrl.trim() });
          }}>
            <div>
              <Label htmlFor="remote-proxy-url">{t("settings.remoteProxy")}</Label>
              <p id="remote-proxy-target" className="mt-0.5 text-xs text-muted-foreground">
                {t("settings.remoteProxyTarget", { target: `http://127.0.0.1:${remote.port}` })}
              </p>
            </div>
            <div className="flex items-center gap-2">
              <Input
                id="remote-proxy-url"
                type="url"
                aria-label={t("settings.remoteProxyUrl")}
                aria-describedby="remote-proxy-target"
                placeholder="https://arco.example.com"
                autoCapitalize="none"
                spellCheck={false}
                disabled={busy}
                value={externalUrl}
                onChange={(event) => setExternalUrl(event.target.value)}
              />
              <Button size="sm" variant="outline" type="submit" disabled={busy || !externalUrl.trim()}>
                {t("settings.remoteStart")}
              </Button>
            </div>
          </form> : null}
        </Group>
        <Group className="mt-4">
          <RemoteResumeSetting error={remote.resumeError} relay={!!remote.relayProfileId} />
        </Group>
      </div> : null}

      {!readOnly && address ? <div>
        <SectionTitle
          title={t("settings.pairDevice")}
          action={
            <Button size="sm" variant="outline" disabled={busy} onClick={createPairing}>
              <SmartphoneIcon />
              {visiblePairing ? t("settings.newCode") : t("settings.pairDevice")}
            </Button>
          }
        />
        {visiblePairing ? <PairingDetails pairing={visiblePairing} /> : null}
      </div> : null}

      <div>
        <SectionTitle title={t("settings.devices")} />
        <Group>
          {remote.devices.length === 0 ? <Row label={<span className="text-muted-foreground">{t("settings.noDevices")}</span>} /> : null}
          {remote.devices.map((device) => <PairedDevice key={device.id} device={device} />)}
        </Group>
      </div>
      <Dialog open={stopping} onOpenChange={setStopping}>
        <DialogPopup className="max-w-sm">
          <div className="flex flex-col gap-4 p-5">
            <DialogTitle>{t("settings.remoteStop")}</DialogTitle>
            <DialogDescription>{t("settings.remoteStopConfirm", { computer: app?.hostname ?? "" })}</DialogDescription>
            <div className="flex justify-end gap-2">
              <Button variant="ghost" onClick={() => setStopping(false)}>{t("common.cancel")}</Button>
              <Button variant="destructive" onClick={stop}>{t("settings.remoteStop")}</Button>
            </div>
          </div>
        </DialogPopup>
      </Dialog>
    </section>
  );
}

function tailscaleReady(tailscale: TailscaleStatus) {
  return tailscale.installed && tailscale.running && tailscale.httpsReady;
}

/** First-run checklist; Arco can see whether the first two steps are done. */
function TailscaleSetup({ tailscale }: { tailscale: TailscaleStatus }) {
  const t = useT();
  const steps = [
    {
      done: tailscale.installed && tailscale.running,
      text: t("settings.tailscaleStepInstall"),
      link: { href: "https://tailscale.com/download", label: t("settings.tailscaleDownload") },
    },
    {
      done: tailscale.httpsReady,
      text: t("settings.tailscaleStepHttps"),
      link: { href: "https://login.tailscale.com/admin/dns", label: t("settings.tailscaleDnsSettings") },
    },
    {
      done: false,
      text: t("settings.tailscaleStepServe", { serve: t("settings.tailscaleServe"), pair: t("settings.pairDevice") }),
    },
  ];
  return (
    <ol className="grid gap-2 px-4 py-3 text-xs text-muted-foreground">
      {steps.map((step, index) => (
        <li key={index} className="flex items-start gap-2">
          {step.done ? (
            <CircleCheckIcon role="img" aria-label={t("settings.tailscaleStepDone")} className="mt-px size-3.5 shrink-0 text-success" />
          ) : (
            <span aria-hidden className="mt-px flex size-3.5 shrink-0 items-center justify-center rounded-full border border-border text-[0.5625rem] font-medium tabular-nums">
              {index + 1}
            </span>
          )}
          <span className="min-w-0 text-pretty">
            {step.text}
            {step.link ? <>
              {" "}
              <a
                href={step.link.href}
                target="_blank"
                rel="noreferrer noopener"
                className="inline-flex items-center gap-1 whitespace-nowrap text-foreground underline-offset-2 hover:underline"
              >
                {step.link.label}
                <ExternalLinkIcon aria-hidden className="size-3" />
              </a>
            </> : null}
          </span>
        </li>
      ))}
    </ol>
  );
}

const PRESET_DAYS = [7, 14, 30, 0];

function ActivityWindow() {
  const t = useT();
  const days = usePrefs((s) => s.sidebarActivityDays);
  const [custom, setCustom] = useState(!PRESET_DAYS.includes(days));
  const [draft, setDraft] = useState(String(days));
  useEffect(() => setDraft(String(days)), [days]);
  const commit = () => {
    const value = Math.round(Number(draft));
    if (Number.isFinite(value) && value > 0 && value !== days) setSidebarActivityDays(Math.min(value, 3650));
    else setDraft(String(days));
  };
  return (
    <div className="flex flex-wrap items-center justify-end gap-2">
      {custom ? (
        <span className="inline-flex items-center gap-1.5 text-xs text-muted-foreground">
          <Input
            type="number"
            min={1}
            max={3650}
            value={draft}
            aria-label={t("settings.activityCustomDays")}
            onChange={(event) => setDraft(event.target.value)}
            onBlur={commit}
            onKeyDown={(event) => event.key === "Enter" && commit()}
            className="h-7 w-16 text-right tabular-nums sm:h-7"
          />
          {t("settings.activityDaysUnit")}
        </span>
      ) : null}
      <Segmented<string>
        value={custom ? "custom" : String(days)}
        onChange={(value) => {
          if (value === "custom") {
            setCustom(true);
            return;
          }
          setCustom(false);
          setSidebarActivityDays(Number(value));
        }}
        options={[
          { value: "7", label: t("settings.activityDays", { n: 7 }) },
          { value: "14", label: t("settings.activityDays", { n: 14 }) },
          { value: "30", label: t("settings.activityDays", { n: 30 }) },
          { value: "0", label: t("settings.activityAll") },
          { value: "custom", label: t("settings.activityCustom") },
        ]}
      />
    </div>
  );
}

const EDITORS = ["auto", "cursor", "code", "zed", "system"] as const;

function EditorSelect({ value, disabled, onChange }: { value: string | null; disabled: boolean; onChange: (value: string | null) => void }) {
  const t = useT();
  const current = value ?? "auto";
  const known = (EDITORS as readonly string[]).includes(current);
  const label = (id: string) => t(`settings.editor.${id as (typeof EDITORS)[number]}`);
  return (
    <Menu>
      <MenuTrigger disabled={disabled} render={<Button size="sm" variant="outline" className="min-w-32 justify-between" />}>
        <span className="truncate">{known ? label(current) : current}</span>
        <ChevronDownIcon className="size-3.5 opacity-70" />
      </MenuTrigger>
      <MenuPopup align="end" className="w-44">
        <MenuRadioGroup value={current} onValueChange={(next: string) => onChange(next === "auto" ? null : next)}>
          {EDITORS.map((id) => (
            <MenuRadioItem key={id} value={id}>
              {label(id)}
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
      </MenuPopup>
    </Menu>
  );
}

function LanguageSelect({ value, labelledBy, onChange }: { value: LanguagePref; labelledBy: string; onChange: (value: LanguagePref) => void }) {
  const t = useT();
  const valueId = useId();
  const currentLabel = value === "system" ? t("settings.languageSystem") : LOCALE_LABELS[value];
  return (
    <Menu>
      <MenuTrigger aria-labelledby={`${labelledBy} ${valueId}`} render={<Button size="sm" variant="outline" className="min-w-36 justify-between" />}>
        <span id={valueId} lang={value === "system" ? undefined : htmlLangTag(value)} className="truncate">
          {currentLabel}
        </span>
        <ChevronDownIcon className="size-3.5 opacity-70" />
      </MenuTrigger>
      <MenuPopup align="end" className="w-44">
        <MenuRadioGroup value={value} onValueChange={(next: string) => onChange(next as LanguagePref)}>
          <MenuRadioItem value="system">{t("settings.languageSystem")}</MenuRadioItem>
          {LOCALES.map((code) => (
            <MenuRadioItem key={code} value={code} lang={htmlLangTag(code)}>
              {LOCALE_LABELS[code]}
            </MenuRadioItem>
          ))}
        </MenuRadioGroup>
      </MenuPopup>
    </Menu>
  );
}

function GeneralSection() {
  const t = useT();
  const languageLabelId = useId();
  const language = usePrefs((s) => s.language);
  const { settings, update } = useSettings();
  const readOnly = useReadOnlyHost();
  const idleMinutes = settings?.idleReleaseMinutes;
  const [idle, setIdle] = useState(() => idleMinutes === undefined ? "" : String(idleMinutes));
  useEffect(() => {
    if (idleMinutes !== undefined) setIdle(String(idleMinutes));
  }, [idleMinutes]);
  return (
    <section>
      <SectionTitle title={t("settings.general")} />
      <Group>
        <Row label={t("settings.language")} labelId={languageLabelId}>
          <LanguageSelect value={language} labelledBy={languageLabelId} onChange={setLanguage} />
        </Row>
      </Group>
      {readOnly ? <p className="mt-4 mb-2 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
      <Group className={readOnly ? undefined : "mt-4"}>
        <Row label={t("settings.externalEditor")} hint={t("settings.externalEditorHint")}>
          <EditorSelect value={settings?.externalEditor ?? null} disabled={readOnly || !settings} onChange={(externalEditor) => void update({ externalEditor })} />
        </Row>
        <Row label={t("settings.idleRelease")} hint={t("settings.idleReleaseHint")}>
          <Input
            type="number"
            min={0}
            disabled={readOnly || !settings}
            value={idle}
            aria-label={t("settings.idleRelease")}
            onChange={(event) => setIdle(event.target.value)}
            onBlur={() => {
              const minutes = Math.max(0, Math.round(Number(idle) || 0));
              if (settings && minutes !== settings.idleReleaseMinutes) void update({ idleReleaseMinutes: minutes });
              else if (settings) setIdle(String(settings.idleReleaseMinutes));
            }}
            className="w-20 text-right tabular-nums"
          />
        </Row>
      </Group>
    </section>
  );
}

const CHILD_LIMITS = [
  { key: "working", label: "settings.childWorking" },
  { key: "wakes", label: "settings.childWakes" },
  { key: "open", label: "settings.childOpen" },
] as const;

/** One of the limits of child sessions. 0 sets none. */
function ChildLimitRow({ label, hint, value, disabled, onChange }: {
  label: string; hint: string; value: number | undefined; disabled: boolean; onChange: (limit: number) => Promise<unknown>;
}) {
  const [text, setText] = useState("");
  useEffect(() => setText(value === undefined ? "" : String(value)), [value]);
  return (
    <Row label={label} hint={hint}>
      <Input
        type="number"
        min={0}
        max={999}
        disabled={disabled || value === undefined}
        value={text}
        aria-label={label}
        onChange={(event) => setText(event.target.value)}
        onBlur={() => {
          // 0 sets no limit, so an empty field must not count as that.
          const limit = text.trim() ? Math.min(999, Math.max(0, Math.round(Number(text) || 0))) : value ?? 0;
          setText(String(limit));
          if (limit !== value) void onChange(limit).then((saved) => { if (!saved) setText(String(value)); });
        }}
        className="w-20 text-right tabular-nums"
      />
    </Row>
  );
}

function ThreadsSection() {
  const t = useT();
  const runningSendMode = usePrefs((s) => s.runningSendMode);
  const { settings, update } = useSettings();
  const readOnly = useReadOnlyHost();
  const showLimits = usePrefs((s) => s.composerShowLimits);
  const usageDisplay = usePrefs((s) => s.usageDisplay);
  const showContext = usePrefs((s) => s.composerShowContext);
  const sidebarOrder = usePrefs((s) => s.sidebarOrder);
  const hideDisabled = usePrefs((s) => s.hideDisabledAgentHistory);
  const bypassMemoryScope = usePrefs((s) => s.bypassMemoryScope);
  const limitsMode: "off" | UsageDisplay = showLimits ? usageDisplay : "off";
  return (
    <section>
      <SectionTitle title={t("settings.threads")} />
      <Group>
        <Row label={t("settings.runningSend")} hint={t("settings.runningSendHint")}>
          <Segmented<ThreadSendMode>
            label={t("settings.runningSend")}
            value={runningSendMode}
            onChange={setRunningSendMode}
            options={[
              { value: "queue", label: t("composer.queue") },
              { value: "steer", label: t("composer.steer") },
            ]}
          />
        </Row>
        <Row label={t("settings.computerUse")} hint={t("settings.computerUseHint")}>
          <Switch
            checked={settings?.computerUse ?? false}
            disabled={readOnly || !settings}
            aria-label={t("settings.computerUse")}
            onCheckedChange={(computerUse) => void update({ computerUse })}
          />
        </Row>
        <Row label={t("settings.childSessions")} hint={t("settings.childSessionsHint")}>
          <Switch
            checked={settings?.childSessions ?? false}
            disabled={readOnly || !settings}
            aria-label={t("settings.childSessions")}
            onCheckedChange={(childSessions) => void update({ childSessions })}
          />
        </Row>
        {CHILD_LIMITS.map(({ key, label }) => (
          <ChildLimitRow key={key} label={t(label)} hint={t(`${label}Hint`)} disabled={readOnly || !settings}
            value={settings?.childLimits?.[key]} onChange={(limit) => update({ childLimits: { [key]: limit } })} />
        ))}
      </Group>
      <SubTitle>{t("settings.usageLimits")}</SubTitle>
      <Group>
        <Row label={t("settings.composerShowLimits")} hint={t("settings.composerShowLimitsHint")}>
          <Segmented<"off" | UsageDisplay>
            label={t("settings.composerShowLimits")}
            value={limitsMode}
            onChange={(value) => {
              setComposerShowLimits(value !== "off");
              if (value !== "off") setUsageDisplay(value);
            }}
            options={[
              { value: "off", label: t("settings.usageDisplay.off") },
              { value: "remaining", label: t("settings.usageDisplay.remaining") },
              { value: "used", label: t("settings.usageDisplay.used") },
            ]}
          />
        </Row>
        <Row label={t("settings.composerShowContext")}>
          <Switch checked={showContext} aria-label={t("settings.composerShowContext")} onCheckedChange={setComposerShowContext} />
        </Row>
      </Group>
      <SubTitle>{t("settings.sidebarHistory")}</SubTitle>
      <Group>
        <Row label={t("settings.sidebarOrder")}>
          <Segmented<SidebarOrder>
            value={sidebarOrder}
            onChange={setSidebarOrder}
            options={[
              { value: "projects", label: t("settings.sidebarOrder.projects") },
              { value: "quickChats", label: t("settings.sidebarOrder.quickChats") },
            ]}
          />
        </Row>
        <Row label={t("settings.activityWindow")} hint={t("settings.activityWindowHint")}>
          <ActivityWindow />
        </Row>
        <Row label={t("settings.hideDisabledHistory")} hint={t("settings.hideDisabledHistoryHint")}>
          <Switch checked={hideDisabled} aria-label={t("settings.hideDisabledHistory")} onCheckedChange={setHideDisabledAgentHistory} />
        </Row>
      </Group>
      <SubTitle>{t("settings.permissions")}</SubTitle>
      <Group>
        <Row label={t("settings.bypassMemory")} hint={t("settings.bypassMemoryHint")}>
          <Segmented<BypassMemoryScope>
            value={bypassMemoryScope}
            onChange={setBypassMemoryScope}
            options={[
              { value: "project", label: t("settings.bypassMemory.project") },
              { value: "global", label: t("settings.bypassMemory.global") },
            ]}
          />
        </Row>
      </Group>
    </section>
  );
}

function FontFamilyRow({
  label,
  hint,
  value,
  requireMonospace,
  onChange,
}: {
  label: string;
  hint: string;
  value: string;
  requireMonospace?: boolean;
  onChange: (next: string) => void;
}) {
  const t = useT();
  const labelId = useId();
  const [invalid, setInvalid] = useState(false);

  useEffect(() => {
    setInvalid(false);
  }, [value]);

  return (
    <Row
      label={label}
      labelId={labelId}
      hint={invalid ? <span className="text-warning-foreground">{t(requireMonospace ? "settings.fontInvalidMono" : "settings.fontInvalid")}</span> : hint}
    >
      <FontPicker
        labelId={labelId}
        value={value}
        defaultLabel={t("settings.fontScale.default")}
        requireMonospace={requireMonospace}
        onChange={onChange}
        onInvalidChange={setInvalid}
      />
    </Row>
  );
}

function AppearanceSection() {
  const t = useT();
  const theme = usePrefs((s) => s.theme);
  const fontStyle = usePrefs((s) => s.fontStyle);
  const chatFontSize = usePrefs((s) => s.chatFontSize);
  const activeScale = fontScaleForSize(chatFontSize);
  const [sizeDraft, setSizeDraft] = useState<string | null>(null);
  const fontSans = usePrefs((s) => s.fontSans);
  const fontMono = usePrefs((s) => s.fontMono);
  const codeWrap = usePrefs((s) => s.codeWrap);
  const chatWidth = usePrefs((s) => s.chatWidth);
  const paperGrain = usePrefs((s) => s.paperGrain);

  const parseFontSizeDraft = (raw: string): number | null => {
    const ascii = raw
      .trim()
      .replace(/[０-９]/g, (ch) => String.fromCharCode(ch.charCodeAt(0) - 0xfee0))
      .replace(/[，．,]/g, ".");
    if (!/^\d+(?:\.\d+)?$/.test(ascii)) return null;
    const parsed = Number(ascii);
    return Number.isFinite(parsed) ? parsed : null;
  };

  const commitFontSize = (raw: string) => {
    const parsed = parseFontSizeDraft(raw);
    if (parsed !== null) setChatFontSize(parsed);
    setSizeDraft(null);
  };

  return (
    <section>
      <SectionTitle title={t("settings.appearance")} />
      <Group>
        <Row label={t("settings.theme")}>
          <Segmented<ThemePref>
            value={theme}
            onChange={setTheme}
            options={[
              { value: "light", label: t("settings.themeLight"), icon: SunIcon },
              { value: "dark", label: t("settings.themeDark"), icon: MoonIcon },
              { value: "system", label: t("settings.themeSystem"), icon: MonitorIcon },
            ]}
          />
        </Row>
      </Group>
      <ThemeGallery />
      <Group className="mt-3">
        <Row label={t("settings.paperGrain")} hint={t("settings.paperGrainHint")}>
          <Switch checked={paperGrain} aria-label={t("settings.paperGrain")} onCheckedChange={setPaperGrain} />
        </Row>
      </Group>
      <SubTitle>{t("settings.readingLayout")}</SubTitle>
      <Group>
        <Row label={t("settings.fontStyle")} hint={t("settings.fontStyleHint")}>
          <Segmented<FontStyle>
            value={fontStyle}
            onChange={setFontStyle}
            options={[
              { value: "sans", label: t("settings.font.sans") },
              { value: "serif", label: t("settings.font.serif") },
              { value: "mono", label: t("settings.font.mono") },
            ]}
          />
        </Row>
        <Row label={t("settings.fontScale")}>
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Segmented<FontScale>
              value={(activeScale ?? "") as FontScale}
              onChange={(scale) => {
                setSizeDraft(null);
                setFontScale(scale);
              }}
              options={[
                { value: "compact", label: t("settings.fontScale.compact") },
                { value: "default", label: t("settings.fontScale.default") },
                { value: "large", label: t("settings.fontScale.large") },
                { value: "xlarge", label: t("settings.fontScale.xlarge") },
              ]}
            />
            <div className="flex items-center gap-1.5">
              <Input
                type="text"
                inputMode="decimal"
                value={sizeDraft ?? String(chatFontSize)}
                aria-label={`${t("settings.fontScale")} (${MIN_CHAT_FONT_SIZE}–${MAX_CHAT_FONT_SIZE} px)`}
                onChange={(event) => setSizeDraft(event.currentTarget.value)}
                onBlur={(event) => commitFontSize(event.currentTarget.value)}
                onKeyDown={(event) => {
                  if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                  if (event.key === "Enter") {
                    event.preventDefault();
                    event.currentTarget.blur();
                  } else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
                    event.preventDefault();
                    const parsed = sizeDraft !== null ? parseFontSizeDraft(sizeDraft) : null;
                    const start = parsed ?? chatFontSize;
                    const delta = event.key === "ArrowUp" ? 0.5 : -0.5;
                    setSizeDraft(null);
                    setChatFontSize(start + delta);
                  } else if (event.key === "Escape") {
                    event.preventDefault();
                    event.stopPropagation();
                    setSizeDraft(null);
                  }
                }}
                className="h-8 w-16 px-2 text-center text-xs tabular-nums"
              />
              <span className="text-xs text-muted-foreground">px</span>
            </div>
          </div>
        </Row>
        <Row label={t("settings.chatWidth")}>
          <Segmented<ChatWidth>
            value={chatWidth}
            onChange={setChatWidth}
            options={[
              { value: "standard", label: t("settings.chatWidth.standard") },
              { value: "wide", label: t("settings.chatWidth.wide") },
              { value: "full", label: t("settings.chatWidth.full") },
            ]}
          />
        </Row>
      </Group>
      <SubTitle>{t("settings.typographyCode")}</SubTitle>
      <Group>
        <FontFamilyRow
          label={t("settings.interfaceFont")}
          hint={t("settings.interfaceFontHint")}
          value={fontSans}
          onChange={setFontSans}
        />
        <FontFamilyRow
          label={t("settings.codeFont")}
          hint={t("settings.codeFontHint")}
          value={fontMono}
          requireMonospace
          onChange={setFontMono}
        />
        <Row label={t("settings.codeWrap")} hint={t("settings.codeWrapHint")}>
          <Switch checked={codeWrap} aria-label={t("settings.codeWrap")} onCheckedChange={setCodeWrap} />
        </Row>
      </Group>
    </section>
  );
}

function NotificationsSection() {
  const t = useT();
  const { settings, update } = useSettings();
  const app = useStore((s) => s.app);
  const readOnly = useReadOnlyHost();
  const notif = resolvedNotificationSettings(settings);
  const disabled = readOnly || !settings;
  const alertsOff = notif.mode === "off";
  const modes: NotificationMode[] = ["off", "notifications", "sound", "notifications_and_sound"];
  const modeLabel = (mode: NotificationMode) => t(`settings.notificationsMode.${mode}`);
  const patchNotif = (patch: Partial<NotificationSettings>) => void update({ notifications: patch });
  const testAlert = () => {
    unlockNotificationAudio();
    if (alertsOff) {
      toast.info(t("settings.notificationsTestOff"));
      return;
    }
    if (hasSound(notif.mode)) void playNotificationChime("complete");
    if (hasPopup(notif.mode)) {
      if (readOnly) {
        toast.info(t("settings.remoteReadOnly"));
      } else {
        void client()
          .request("app.notify", {
            title: t("app.name"),
            body: t("settings.notificationsTestBody"),
          })
          .then(() => {
            if (app?.remoteClient) toast.info(t("settings.notificationsTestThere", { computer: app.hostname }));
          })
          .catch((error) => toast.error(errorMessage(error)));
      }
    } else if (notif.mode === "sound") {
      toast.success(t("settings.notificationsTestSound"));
    }
  };
  return (
    <section>
      <SectionTitle
        title={t("settings.notifications")}
        action={
          <Button size="sm" variant="outline" onClick={testAlert}>
            <BellIcon />
            {t("settings.notificationsTest")}
          </Button>
        }
      />
      {readOnly ? <p className="mb-3 text-xs text-muted-foreground">{t("settings.remoteReadOnly")}</p> : null}
      <Group>
        <Row label={t("settings.notificationsMode")} hint={t("settings.notificationsHint")}>
          <Menu>
            <MenuTrigger disabled={disabled} render={<Button size="sm" variant="outline" className="min-w-40 justify-between" />}>
              <span className="truncate">{modeLabel(notif.mode)}</span>
              <ChevronDownIcon className="size-3.5 opacity-70" />
            </MenuTrigger>
            <MenuPopup align="end" className="w-48">
              <MenuRadioGroup
                value={notif.mode}
                onValueChange={(next) => {
                  const mode = next as NotificationMode;
                  if (hasSound(mode)) unlockNotificationAudio();
                  patchNotif({ mode });
                }}
              >
                {modes.map((mode) => (
                  <MenuRadioItem key={mode} value={mode}>
                    {modeLabel(mode)}
                  </MenuRadioItem>
                ))}
              </MenuRadioGroup>
            </MenuPopup>
          </Menu>
        </Row>
        {!alertsOff ? (
          <Row label={t("settings.notificationsBackgroundOnly")} hint={t("settings.notificationsBackgroundOnlyHint")}>
            <Switch
              checked={notif.backgroundOnly}
              disabled={disabled}
              aria-label={t("settings.notificationsBackgroundOnly")}
              onCheckedChange={(backgroundOnly) => patchNotif({ backgroundOnly })}
            />
          </Row>
        ) : null}
      </Group>
      {!alertsOff ? (
        <>
          <SubTitle>{t("settings.notificationsEvents")}</SubTitle>
          <Group>
            <Row label={t("settings.notificationsOnComplete")}>
              <Switch
                checked={notif.onComplete}
                disabled={disabled}
                aria-label={t("settings.notificationsOnComplete")}
                onCheckedChange={(onComplete) => patchNotif({ onComplete })}
              />
            </Row>
            <Row label={t("settings.notificationsOnInput")}>
              <Switch
                checked={notif.onInput}
                disabled={disabled}
                aria-label={t("settings.notificationsOnInput")}
                onCheckedChange={(onInput) => patchNotif({ onInput })}
              />
            </Row>
            <Row label={t("settings.notificationsOnError")}>
              <Switch
                checked={notif.onError}
                disabled={disabled}
                aria-label={t("settings.notificationsOnError")}
                onCheckedChange={(onError) => patchNotif({ onError })}
              />
            </Row>
          </Group>
        </>
      ) : null}
      <SubTitle>{t("settings.notificationsBadgeGroup")}</SubTitle>
      <Group>
        <Row label={t("settings.notificationsBadge")} hint={t("settings.notificationsBadgeHint")}>
          <Switch
            checked={notif.badgeEnabled}
            disabled={disabled}
            aria-label={t("settings.notificationsBadge")}
            onCheckedChange={(badgeEnabled) => patchNotif({ badgeEnabled })}
          />
        </Row>
        {notif.badgeEnabled ? (
          <>
            <Row label={t("settings.notificationsBadgeScope")}>
              <Segmented<BadgeScope>
                value={notif.badgeScope}
                disabled={disabled}
                onChange={(badgeScope) => patchNotif({ badgeScope })}
                options={[
                  { value: "attention", label: t("settings.notificationsBadgeScope.attention") },
                  { value: "needs_input", label: t("settings.notificationsBadgeScope.needs_input") },
                ]}
              />
            </Row>
            <Row label={t("settings.notificationsBadgeClear")}>
              <Segmented<BadgeClearMode>
                value={notif.badgeClear}
                disabled={disabled}
                onChange={(badgeClear) => patchNotif({ badgeClear })}
                options={[
                  { value: "on_thread_open", label: t("settings.notificationsBadgeClear.on_thread_open") },
                  { value: "on_window_focus", label: t("settings.notificationsBadgeClear.on_window_focus") },
                ]}
              />
            </Row>
          </>
        ) : null}
      </Group>
    </section>
  );
}

function AboutSection() {
  const t = useT();
  const app = useStore((s) => s.app);
  const updateCheck = useStore((s) => s.updateCheck);
  const updateChecking = useStore((s) => s.updateChecking);
  const updateInstalling = useStore((s) => s.updateInstalling);
  const updateConfirm = useStore((s) => s.updateConfirm);
  const updateProgress = useStore((s) => s.updateProgress);
  const readOnly = useReadOnlyHost();

  const progressPercent =
    updateProgress?.totalBytes && updateProgress.totalBytes > 0
      ? Math.min(100, Math.round((updateProgress.downloadedBytes / updateProgress.totalBytes) * 100))
      : 0;

  const statusText = updateProgress?.error
    ? updateProgress.error
    : updateInstalling || (updateProgress && !updateProgress.done)
      ? updateProgress?.stage === "installing"
        ? t("update.installing")
        : t("update.downloading", { percent: progressPercent })
      : updateProgress?.stage === "restarting"
        ? t("update.restarting")
        : updateCheck?.available && updateCheck.latestVersion
          ? t("update.available", { version: updateCheck.latestVersion })
          : updateCheck
            ? t("update.upToDate")
            : t("update.notChecked");

  return (
    <section>
      <SectionTitle title={t("settings.about")} />
      <Group>
        <Row label={t("settings.version")}>
          <span className="font-mono text-xs text-muted-foreground">{app?.version}</span>
        </Row>
        <Row label={t("update.title")} hint={statusText}>
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Button
              size="sm"
              variant="outline"
              disabled={updateChecking || updateInstalling}
              onClick={() => void actions.checkUpdate(false)}
            >
              {updateChecking ? <Spinner className="size-3.5" /> : <RefreshCwIcon className="size-3.5" />}
              {updateChecking ? t("update.checking") : t("update.check")}
            </Button>
            {updateCheck?.available && !readOnly ? (
              <Button
                size="sm"
                disabled={updateChecking || updateInstalling}
                onClick={() => void actions.installUpdate()}
              >
                {updateInstalling ? <Spinner className="size-3.5" /> : <DownloadIcon className="size-3.5" />}
                {updateCheck.canAutoInstall ? t("update.installRestart") : t("update.downloadPage")}
              </Button>
            ) : null}
          </div>
        </Row>
        {updateProgress && !updateProgress.done && updateProgress.stage === "downloading" ? (
          <div className="px-4 py-2.5">
            <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
              <div className="h-full bg-primary transition-[width]" style={{ width: `${progressPercent}%` }} />
            </div>
          </div>
        ) : null}
        {updateCheck?.available && (updateCheck.notes || updateCheck.releaseUrl) ? (
          <div className="px-4 py-3">
            <div className="flex items-baseline justify-between gap-3">
              <div className="text-sm font-medium text-foreground">
                {t("update.whatsNew", { version: `v${updateCheck.latestVersion ?? ""}` })}
              </div>
              {updateCheck.releaseUrl ? (
                <a
                  href={updateCheck.releaseUrl}
                  target="_blank"
                  rel="noreferrer noopener"
                  className="inline-flex shrink-0 items-center gap-1 text-xs text-muted-foreground underline-offset-2 hover:text-foreground hover:underline"
                >
                  {t("update.viewRelease")}
                  <ExternalLinkIcon aria-hidden className="size-3" />
                </a>
              ) : null}
            </div>
            {updateCheck.notes ? (
              <div className="mt-2 max-h-72 overflow-y-auto pe-1">
                <Markdown text={updateCheck.notes} fileRefs={false} className="text-sm leading-relaxed text-foreground/90" />
              </div>
            ) : null}
          </div>
        ) : null}
        <Row label={t("settings.dataDir")}>
          <span className="max-w-xs truncate font-mono text-xs text-muted-foreground">{app?.dataDir}</span>
        </Row>
        <Row label={t("settings.host")}>
          <span className="font-mono text-xs text-muted-foreground">
            {app?.hostname} · {app?.platform}
          </span>
        </Row>
        <Row label={t("settings.protocol")}>
          <span className="font-mono text-xs text-muted-foreground">v{app?.protocolVersion}</span>
        </Row>
      </Group>
      {updateConfirm ? (
        <Dialog open onOpenChange={(open) => !open && actions.dismissUpdateConfirm()}>
          <DialogPopup className="max-w-md">
            <div className="flex flex-col gap-4 p-5">
              <div className="flex flex-col gap-1.5 pe-8">
                <DialogTitle>{t(app?.remoteClient ? "update.installRestart" : "update.activeWorkTitle")}</DialogTitle>
                <DialogDescription>
                  {app?.remoteClient ? t("update.thereConfirm", { computer: app.hostname }) : t("update.activeWorkBody")}
                </DialogDescription>
              </div>
              <div className="flex justify-end gap-2">
                <Button variant="ghost" onClick={() => actions.dismissUpdateConfirm()}>
                  {t("common.cancel")}
                </Button>
                <Button
                  variant="destructive"
                  onClick={() => void actions.installUpdate(true)}
                >
                  {t(app?.remoteClient ? "update.installRestart" : "update.activeWorkConfirm")}
                </Button>
              </div>
            </div>
          </DialogPopup>
        </Dialog>
      ) : null}
    </section>
  );
}
