import { create } from "zustand";
import type { ThreadSendMode, ThreadSource } from "~/api/types";
import { setDesktopZoom } from "~/lib/desktopChrome";
import { cssFontFamilies, DEFAULT_MONO_FONT_STACK, DEFAULT_SANS_FONT_STACK } from "~/lib/fonts";
import {
  type CustomTheme,
  type ThemeMode,
  type ThemePaletteTokens,
  DEFAULT_THEME_ID,
  findBuiltInTheme,
  resolveTheme,
  sanitizeCustomTheme,
  themeMode,
  themeTokens,
  writeTokens,
} from "~/styles/themes";

export type ThemePref = "light" | "dark" | "system";
export const LOCALES = ["en", "zh", "zh-Hant", "ja", "ko", "es", "de", "fr"] as const;
export type Locale = (typeof LOCALES)[number];
export type LanguagePref = "system" | Locale;
export const LOCALE_LABELS: Record<Locale, string> = {
  en: "English",
  zh: "简体中文",
  "zh-Hant": "繁體中文",
  ja: "日本語",
  ko: "한국어",
  es: "Español",
  de: "Deutsch",
  fr: "Français",
};

const ZH_HANT_SUBTAGS = new Set(["hant", "tw", "hk", "mo"]);
const ZH_HANS_SUBTAGS = new Set(["hans", "cn", "sg"]);

export function normalizeLocale(value: unknown): Locale | null {
  if (typeof value !== "string") return null;
  const cleaned = value.trim().split(/[.@]/, 1)[0]?.toLowerCase().replace(/_/g, "-");
  if (!cleaned) return null;
  const parts = cleaned.split("-").filter(Boolean);
  const base = parts[0];
  if (!base) return null;
  if (base === "zh") {
    for (const sub of parts.slice(1)) {
      if (sub.length === 1) break;
      if (ZH_HANT_SUBTAGS.has(sub)) return "zh-Hant";
      if (ZH_HANS_SUBTAGS.has(sub)) return "zh";
    }
    return "zh";
  }
  if (base === "en" || base === "ja" || base === "ko" || base === "es" || base === "de" || base === "fr") {
    return base;
  }
  return null;
}

export function normalizeLanguagePref(value: unknown): LanguagePref | null {
  if (typeof value !== "string") return null;
  if (value.trim().toLowerCase() === "system") return "system";
  return normalizeLocale(value);
}

export function htmlLangTag(lang: Locale): string {
  return lang === "zh" ? "zh-CN" : lang;
}
export type SidebarScope = "all" | "arco";
export type SidebarOrder = "projects" | "quickChats";
export type FontStyle = "sans" | "serif" | "mono";
export type FontScale = "compact" | "default" | "large" | "xlarge";
export type ChatWidth = "standard" | "wide" | "full";
export type BypassMemoryScope = "project" | "global";
export type UsageDisplay = "remaining" | "used";

export interface Filters {
  agentIds: string[];
  sources: ThreadSource[];
  showArchived: boolean;
  showHidden: boolean;
  showInternal: boolean;
}

export const THREAD_SOURCES = ["arco", "desktop", "cli", "exec", "ide", "cloud", "unknown"] as const satisfies readonly ThreadSource[];

export function sanitizeFilters(value: unknown): Filters {
  const filters = value && typeof value === "object" ? (value as Partial<Record<keyof Filters, unknown>>) : {};
  const sources = Array.isArray(filters.sources) ? filters.sources : [];
  return {
    agentIds: Array.isArray(filters.agentIds)
      ? [...new Set(filters.agentIds.filter((id): id is string => typeof id === "string" && id.trim().length > 0))]
      : [],
    sources: THREAD_SOURCES.filter((source) => sources.includes(source)),
    showArchived: filters.showArchived === true,
    showHidden: filters.showHidden === true,
    showInternal: filters.showInternal === true,
  };
}

export interface AgentOptionMemory {
  model?: string;
  options?: Record<string, string>;
  byModel?: Record<string, Record<string, string>>;
  danger?: Record<string, string>;
  dangerByProject?: Record<string, Record<string, string>>;
}

/** Everything the UI remembers per device. The core stores it (`prefs.get` / `prefs.set`) so it
 * survives web views without persistent storage; localStorage is only a cache for a fast start. */
export interface PrefsData {
  theme?: ThemePref;
  language?: LanguagePref;
  /** Explicit expand (true) or collapse (false) per project path; missing means the sidebar decides. */
  projectExpanded?: Record<string, boolean>;
  filters?: Filters;
  /** Projects active within this many days stay in the main list; 0 keeps all of them. */
  sidebarActivityDays?: number;
  sidebarCollapsed?: boolean;
  /** `arco` limits the sidebar to threads started in Arco; search still covers everything. */
  sidebarScope?: SidebarScope;
  /** Which of Projects and Quick chats comes first in the sidebar. */
  sidebarOrder?: SidebarOrder;
  /** Explicit open (true) or closed (false) state of sidebar groups (older, missing, automated runs). */
  sidebarGroupsOpen?: Record<string, boolean>;
  sidebarWidth?: number;
  drawerWidth?: number;
  fileTreeWidth?: number | null;
  /** Width the conversation keeps beside file and Git views; null keeps half its usual width. */
  workspaceChatWidth?: number | null;
  gitTreeWidth?: number | null;
  gitCommitWidth?: number | null;
  /** Width of the blame column beside source lines; null keeps its default. */
  blameWidth?: number | null;
  uiZoom?: number;
  hideDisabledAgentHistory?: boolean;
  lastAgent?: string;
  lastProject?: string;
  themeId?: string;
  customThemes?: CustomTheme[];
  fontStyle?: FontStyle;
  fontScale?: FontScale;
  chatFontSize?: number | null;
  fontSans?: string;
  fontMono?: string;
  codeWrap?: boolean;
  chatWidth?: ChatWidth;
  paperGrain?: boolean;
  /** Completed background threads awaiting inspection, persisted per device. */
  unreadCompleted?: Record<string, boolean>;
  /** Opaque background of the active palette; the desktop shell paints its window with it. */
  themeBg?: string;
  sshBackground?: string | null;
  sshRecent?: string[];
  /** Whether the list of SSH sessions beside the terminal is shown. */
  sshSessionList?: boolean;
  /** Last sign-in choice per SSH target; the password itself lives in the Windows credential store. */
  sshLogins?: Record<string, SshLoginPref>;
  /** Where dangerous/bypass permission modes are remembered: per project (default) or globally per agent. */
  bypassMemoryScope?: BypassMemoryScope;
  /** Show the agent's rate-limit windows in the composer footer. */
  composerShowLimits?: boolean;
  /** Show the context-window ring in the composer footer. */
  composerShowContext?: boolean;
  runningSendMode?: ThreadSendMode;
  /** Whether rate limits read as percent remaining (default) or percent used. */
  usageDisplay?: UsageDisplay;
  /** Remembered non-default options per agent id. */
  agentOptions?: Record<string, AgentOptionMemory>;
}

export type SshLoginPref = { auth: "private_key" | "password"; remember?: boolean; identity?: string };

const SSH_RECENT = 6;
const SSH_LOGINS = 32;
const CACHE_KEY = "arco:prefs";
const query = new URLSearchParams(location.search);

function readCache(): PrefsData {
  try {
    const raw = localStorage.getItem(CACHE_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : null;
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as PrefsData) : {};
  } catch {
    return {};
  }
}

let data: PrefsData = readCache();
let pushRemote: ((prefs: PrefsData) => Promise<unknown>) | null = null;
let pushTimer: ReturnType<typeof setTimeout> | null = null;
let pending: PrefsData = {};
let sending: PrefsData | null = null;

function writeCache() {
  try {
    localStorage.setItem(CACHE_KEY, JSON.stringify(data));
  } catch {
    // No persistent storage in this web view; the core keeps the preferences.
  }
}

export function getPrefs(): PrefsData {
  return data;
}

export function savePrefs(patch: Partial<PrefsData>, immediate = false) {
  data = { ...data, ...patch };
  pending = { ...pending, ...patch };
  writeCache();
  if (immediate) {
    flushPrefs();
    return;
  }
  if (!pushRemote) return;
  if (pushTimer) clearTimeout(pushTimer);
  pushTimer = setTimeout(flushPrefs, 300);
}

export function flushPrefs() {
  if (pushTimer) {
    clearTimeout(pushTimer);
    pushTimer = null;
  }
  if (!pushRemote || sending === data || Object.keys(pending).length === 0) return;
  const snapshot = data;
  sending = snapshot;
  const done = () => {
    if (sending === snapshot) sending = null;
  };
  void pushRemote(snapshot).then(() => {
    if (data === snapshot) pending = {};
    done();
  }, done);
}

/** Called once the connection is up. Stored preferences win; if the core has none yet, the local
 * cache is uploaded so nothing the user chose is lost. */
export function connectPrefs(remote: PrefsData | null, push: (prefs: PrefsData) => Promise<unknown>) {
  pushRemote = push;
  if (remote && Object.keys(remote).length > 0) {
    data = { ...data, ...remote, ...pending };
  } else {
    pending = data;
  }
  if (data.filters !== undefined) data = { ...data, filters: sanitizeFilters(data.filters) };
  writeCache();
  usePrefs.setState(derived(data));
  applyTheme();
  applyLanguage();
  flushPrefs();
  return data;
}

window.addEventListener("beforeunload", flushPrefs);
window.addEventListener("pagehide", flushPrefs);

const THEMES = ["light", "dark", "system"] as const;
const FONT_STYLES = ["sans", "serif", "mono"] as const;
const FONT_SCALES = ["compact", "default", "large", "xlarge"] as const;
const CHAT_WIDTHS = ["standard", "wide", "full"] as const;

export const FONT_SCALE_PX: Record<FontScale, number> = {
  compact: 13,
  default: 14,
  large: 15.5,
  xlarge: 17,
};
export const MIN_CHAT_FONT_SIZE = 11;
export const MAX_CHAT_FONT_SIZE = 24;

export function clampChatFontSize(value: unknown): number | null {
  if (typeof value !== "number" || !Number.isFinite(value)) return null;
  return Math.round(Math.min(MAX_CHAT_FONT_SIZE, Math.max(MIN_CHAT_FONT_SIZE, value)) * 10) / 10;
}

export function fontScaleForSize(px: number): FontScale | null {
  for (const scale of FONT_SCALES) {
    if (Math.abs(FONT_SCALE_PX[scale] - px) < 0.05) return scale;
  }
  return null;
}

function pick<T extends string>(value: string | undefined, allowed: readonly T[], fallback: T, override: string | null): T {
  const chosen = override ?? value;
  return allowed.includes(chosen as T) ? (chosen as T) : fallback;
}

export const SIDEBAR_MIN = 200;
export const SIDEBAR_MAX = 420;
export const SIDEBAR_DEFAULT = 256;

export function clampSidebarWidth(width: number) {
  return Math.round(Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, width)));
}

export const ZOOM_MIN = 0.8;
export const ZOOM_MAX = 1.5;

export function clampUiZoom(zoom: number) {
  if (!Number.isFinite(zoom)) return 1;
  return Math.round(Math.min(ZOOM_MAX, Math.max(ZOOM_MIN, zoom)) * 100) / 100;
}

export const DRAWER_MIN = 340;
export const DRAWER_MAX = 960;

export function clampDrawerWidth(width: number) {
  return Math.round(Math.min(DRAWER_MAX, Math.max(DRAWER_MIN, width)));
}

export const FILE_TREE_MIN = 120;

/** Beside file and Git views the conversation keeps at least this much width. */
export const WORKSPACE_CHAT_MIN = 320;

function clampWorkspaceChatWidth(width: number | null | undefined): number | null {
  return typeof width === "number" && Number.isFinite(width) ? Math.round(Math.max(WORKSPACE_CHAT_MIN, width)) : null;
}

function clampFileTreeWidth(width: number | null | undefined): number | null {
  return typeof width === "number" && Number.isFinite(width)
    ? Math.round(Math.min(DRAWER_MAX, Math.max(FILE_TREE_MIN, width)))
    : null;
}

export const BLAME_MIN = 96;
export const BLAME_MAX = 720;

export function clampBlameWidth(width: number | null | undefined): number | null {
  return typeof width === "number" && Number.isFinite(width)
    ? Math.round(Math.min(BLAME_MAX, Math.max(BLAME_MIN, width)))
    : null;
}

function sanitizeUnreadCompleted(value: unknown): Record<string, boolean> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  const out: Record<string, boolean> = {};
  for (const [key, flag] of Object.entries(value as Record<string, unknown>)) {
    if (flag === true && key.length > 0) out[key] = true;
  }
  return out;
}

function activityDays(value: unknown) {
  return typeof value === "number" && Number.isFinite(value) && value >= 0 ? Math.round(value) : 14;
}

function customThemes(value: unknown): CustomTheme[] {
  if (!Array.isArray(value)) return [];
  return value.map(sanitizeCustomTheme).filter((theme): theme is CustomTheme => theme !== null);
}

interface UiPrefs {
  theme: ThemePref;
  sshBackground: string | null;
  sshRecent: string[];
  sshSessionList: boolean;
  sshLogins: Record<string, SshLoginPref>;
  language: LanguagePref;
  sidebarActivityDays: number;
  hideDisabledAgentHistory: boolean;
  sidebarCollapsed: boolean;
  sidebarScope: SidebarScope;
  sidebarOrder: SidebarOrder;
  sidebarGroupsOpen: Record<string, boolean>;
  sidebarWidth: number;
  drawerWidth: number;
  fileTreeWidth: number | null;
  workspaceChatWidth: number | null;
  gitTreeWidth: number | null;
  gitCommitWidth: number | null;
  blameWidth: number | null;
  uiZoom: number;
  themeId: string;
  customThemes: CustomTheme[];
  fontStyle: FontStyle;
  fontScale: FontScale;
  chatFontSize: number;
  fontSans: string;
  fontMono: string;
  codeWrap: boolean;
  chatWidth: ChatWidth;
  paperGrain: boolean;
  bypassMemoryScope: BypassMemoryScope;
  composerShowLimits: boolean;
  composerShowContext: boolean;
  runningSendMode: ThreadSendMode;
  usageDisplay: UsageDisplay;
  systemDark: boolean;
}

const media = matchMedia("(prefers-color-scheme: dark)");

/** `?palette=<theme id>` previews a theme for one session (screenshots); other values are ignored. */
function paletteOverride(prefs: PrefsData): string | null {
  const id = query.get("palette");
  if (!id) return null;
  return findBuiltInTheme(id) || prefs.customThemes?.some((theme) => theme?.id === id) ? id : null;
}

function derived(prefs: PrefsData): UiPrefs {
  return {
    theme: pick(prefs.theme, THEMES, "system", query.get("theme")),
    sshBackground: sshBackgroundOf(prefs.sshBackground),
    sshRecent: Array.isArray(prefs.sshRecent) ? prefs.sshRecent.filter((target) => typeof target === "string" && target.length <= 255).slice(0, SSH_RECENT) : [],
    sshSessionList: prefs.sshSessionList ?? true,
    sshLogins: sshLoginsOf(prefs.sshLogins),
    language: normalizeLanguagePref(query.get("lang")) ?? normalizeLanguagePref(prefs.language) ?? "system",
    sidebarActivityDays: activityDays(prefs.sidebarActivityDays),
    hideDisabledAgentHistory: prefs.hideDisabledAgentHistory ?? true,
    sidebarCollapsed: prefs.sidebarCollapsed ?? false,
    sidebarScope: prefs.sidebarScope === "arco" ? "arco" : "all",
    sidebarOrder: prefs.sidebarOrder === "quickChats" ? "quickChats" : "projects",
    sidebarGroupsOpen: prefs.sidebarGroupsOpen && typeof prefs.sidebarGroupsOpen === "object" ? prefs.sidebarGroupsOpen : {},
    sidebarWidth: clampSidebarWidth(typeof prefs.sidebarWidth === "number" ? prefs.sidebarWidth : SIDEBAR_DEFAULT),
    drawerWidth: clampDrawerWidth(typeof prefs.drawerWidth === "number" ? prefs.drawerWidth : 480),
    fileTreeWidth: clampFileTreeWidth(prefs.fileTreeWidth),
    workspaceChatWidth: clampWorkspaceChatWidth(prefs.workspaceChatWidth),
    gitTreeWidth: clampFileTreeWidth(prefs.gitTreeWidth),
    gitCommitWidth: clampFileTreeWidth(prefs.gitCommitWidth),
    blameWidth: clampBlameWidth(prefs.blameWidth),
    uiZoom: clampUiZoom(typeof prefs.uiZoom === "number" ? prefs.uiZoom : 1),
    themeId: paletteOverride(prefs) ?? (typeof prefs.themeId === "string" && prefs.themeId ? prefs.themeId : DEFAULT_THEME_ID),
    customThemes: customThemes(prefs.customThemes),
    fontStyle: pick(prefs.fontStyle, FONT_STYLES, "sans", null),
    fontScale: pick(prefs.fontScale, FONT_SCALES, "default", null),
    chatFontSize: clampChatFontSize(prefs.chatFontSize) ?? FONT_SCALE_PX[pick(prefs.fontScale, FONT_SCALES, "default", null)],
    fontSans: typeof prefs.fontSans === "string" ? prefs.fontSans.slice(0, 200) : "",
    fontMono: typeof prefs.fontMono === "string" ? prefs.fontMono.slice(0, 200) : "",
    codeWrap: prefs.codeWrap !== false,
    chatWidth: pick(prefs.chatWidth, CHAT_WIDTHS, "standard", null),
    paperGrain: prefs.paperGrain === true,
    bypassMemoryScope: prefs.bypassMemoryScope === "global" ? "global" : "project",
    composerShowLimits: prefs.composerShowLimits !== false,
    composerShowContext: prefs.composerShowContext !== false,
    runningSendMode: prefs.runningSendMode === "steer" ? "steer" : "queue",
    usageDisplay: prefs.usageDisplay === "used" ? "used" : "remaining",
    systemDark: media.matches,
  };
}

export const usePrefs = create<UiPrefs>(() => derived(data));

function sshBackgroundOf(value: unknown): string | null {
  return typeof value === "string" && /^#[\da-f]{6}$/i.test(value) ? value.toLowerCase() : null;
}

export function setSshBackground(value: string | null) {
  const sshBackground = sshBackgroundOf(value);
  if (value !== null && sshBackground === null) return;
  savePrefs({ sshBackground });
  usePrefs.setState({ sshBackground });
}

export function rememberSshTarget(target: string) {
  const sshRecent = [target, ...usePrefs.getState().sshRecent.filter((item) => item !== target)].slice(0, SSH_RECENT);
  savePrefs({ sshRecent });
  usePrefs.setState({ sshRecent });
}

function sshLoginsOf(value: unknown): Record<string, SshLoginPref> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return {};
  const logins: Record<string, SshLoginPref> = {};
  for (const [target, raw] of Object.entries(value).slice(-SSH_LOGINS)) {
    if (target.length > 255 || !raw || typeof raw !== "object") continue;
    const { auth, remember, identity } = raw as Record<string, unknown>;
    if (auth === "password") logins[target] = remember === true ? { auth, remember } : { auth };
    else if (auth === "private_key") logins[target] = typeof identity === "string" && identity ? { auth, identity } : { auth };
  }
  return logins;
}

/** Most recent last, so the oldest choice drops out first. */
export function saveSshLogin(target: string, login: SshLoginPref) {
  const others = Object.entries(usePrefs.getState().sshLogins).filter(([key]) => key !== target);
  const sshLogins = sshLoginsOf(Object.fromEntries([...others, [target, login]]));
  savePrefs({ sshLogins });
  usePrefs.setState({ sshLogins });
}

/** Drops a host from the recent list and forgets how it signs in. */
export function forgetSshTarget(target: string) {
  const state = usePrefs.getState();
  const sshRecent = state.sshRecent.filter((item) => item !== target);
  const sshLogins = Object.fromEntries(Object.entries(state.sshLogins).filter(([key]) => key !== target));
  savePrefs({ sshRecent, sshLogins });
  usePrefs.setState({ sshRecent, sshLogins });
}

export function useSshBackground() {
  return usePrefs((state) => {
    if (state.sshBackground) return state.sshBackground;
    const resolved = resolveTheme(state.themeId, state.customThemes);
    const mode = themeMode(resolved, preferredMode(state.theme, state.systemDark));
    return themeTokens(resolved, mode).bgHex;
  });
}

const FONT_FAMILIES: Record<FontStyle, string> = { sans: "var(--font-sans)", serif: "var(--font-serif)", mono: "var(--font-mono)" };
const CHAT_MAX_WIDTHS: Record<ChatWidth, string> = { standard: "46rem", wide: "60rem", full: "100%" };
const BOOT_BG_KEY = "arco:boot-bg";
const BOOT_MODE_KEY = "arco:boot-mode";

let preview: { mode: ThemeMode; tokens: ThemePaletteTokens } | null = null;

export function preferredMode(theme: ThemePref, systemDark: boolean): ThemeMode {
  return theme === "dark" || (theme === "system" && systemDark) ? "dark" : "light";
}

/** The mode and palette the saved preferences select (ignoring any editor preview). */
function savedPalette() {
  const state = usePrefs.getState();
  const resolved = resolveTheme(state.themeId, state.customThemes);
  const preferred = preferredMode(state.theme, state.systemDark);
  const mode = themeMode(resolved, preferred);
  return {
    mode,
    tokens: themeTokens(resolved, mode),
    forced: resolved.kind === "custom" && resolved.theme.appearance !== "both",
    isDefault: resolved.kind === "builtin" && resolved.theme.id === DEFAULT_THEME_ID,
  };
}

function setAppearanceFlag(flag: "codeWrap" | "paperGrain", enabled: boolean) {
  const { dataset } = document.documentElement;
  if (enabled) dataset[flag] = "true";
  else delete dataset[flag];
}

export function applyTheme() {
  const state = usePrefs.getState();
  const saved = savedPalette();
  const { mode, tokens } = preview ?? saved;
  const root = document.documentElement;
  const dark = mode === "dark";
  const switching = root.classList.contains("dark") !== dark;
  if (switching) {
    root.classList.add("no-transitions");
    root.classList.toggle("dark", dark);
  }
  writeTokens(root, !preview && saved.isDefault ? null : tokens);
  root.style.backgroundColor = "";
  root.dataset.fontStyle = state.fontStyle;
  root.dataset.fontScale = state.fontScale;
  setAppearanceFlag("codeWrap", state.codeWrap);
  const sansList = cssFontFamilies(state.fontSans);
  if (sansList) root.style.setProperty("--font-sans", `${sansList}, ${DEFAULT_SANS_FONT_STACK}`);
  else root.style.removeProperty("--font-sans");
  const monoList = cssFontFamilies(state.fontMono);
  if (monoList) root.style.setProperty("--font-mono", `${monoList}, ${DEFAULT_MONO_FONT_STACK}`);
  else root.style.removeProperty("--font-mono");
  root.style.setProperty("--chat-font-family", FONT_FAMILIES[state.fontStyle]);
  root.style.setProperty("--chat-font-size", `${state.chatFontSize / 16}rem`);
  root.style.setProperty("--chat-content-max-width", CHAT_MAX_WIDTHS[state.chatWidth]);
  root.style.setProperty("--sidebar-width", `${state.sidebarWidth}px`);
  void setDesktopZoom(state.uiZoom);
  setAppearanceFlag("paperGrain", state.paperGrain);
  if (switching) requestAnimationFrame(() => root.classList.remove("no-transitions"));
  if (paletteOverride(data) !== null) return;
  const bgHex = saved.tokens.bgHex;
  try {
    localStorage.setItem(BOOT_BG_KEY, bgHex);
    localStorage.setItem(BOOT_MODE_KEY, saved.forced ? `forced-${saved.mode}` : saved.mode);
  } catch {
    // No persistent storage; the boot script falls back to the default background.
  }
  if (data.themeBg !== bgHex) savePrefs({ themeBg: bgHex });
}

/** Shows a palette on the live app without saving it, until `clearThemePreview`. */
export function previewThemeTokens(mode: ThemeMode, tokens: ThemePaletteTokens) {
  preview = { mode, tokens };
  applyTheme();
}

export function clearThemePreview() {
  if (!preview) return;
  preview = null;
  applyTheme();
}

media.addEventListener("change", () => {
  usePrefs.setState({ systemDark: media.matches });
  applyTheme();
});

export function setTheme(theme: ThemePref) {
  savePrefs({ theme });
  usePrefs.setState({ theme });
  applyTheme();
}

export function setThemeId(themeId: string) {
  savePrefs({ themeId });
  usePrefs.setState({ themeId });
  applyTheme();
}

export function saveCustomTheme(theme: CustomTheme) {
  const current = usePrefs.getState().customThemes;
  const customThemes = current.some((entry) => entry.id === theme.id) ? current.map((entry) => (entry.id === theme.id ? theme : entry)) : [...current, theme];
  savePrefs({ customThemes });
  usePrefs.setState({ customThemes });
  applyTheme();
}

export function deleteCustomTheme(id: string) {
  const state = usePrefs.getState();
  const customThemes = state.customThemes.filter((entry) => entry.id !== id);
  const themeId = state.themeId === id ? DEFAULT_THEME_ID : state.themeId;
  savePrefs(themeId === state.themeId ? { customThemes } : { customThemes, themeId });
  usePrefs.setState({ customThemes, themeId });
  applyTheme();
}

export function setFontStyle(fontStyle: FontStyle) {
  savePrefs({ fontStyle });
  usePrefs.setState({ fontStyle });
  applyTheme();
}

export function setFontScale(fontScale: FontScale) {
  const chatFontSize = FONT_SCALE_PX[fontScale];
  savePrefs({ fontScale, chatFontSize: null });
  usePrefs.setState({ fontScale, chatFontSize });
  applyTheme();
}

export function setChatFontSize(value: number) {
  const chatFontSize = clampChatFontSize(value);
  if (chatFontSize === null) return;
  const matchedScale = fontScaleForSize(chatFontSize);
  if (matchedScale) {
    savePrefs({ fontScale: matchedScale, chatFontSize: null });
    usePrefs.setState({ fontScale: matchedScale, chatFontSize });
  } else {
    savePrefs({ chatFontSize });
    usePrefs.setState({ chatFontSize });
  }
  applyTheme();
}

export function setFontSans(fontSans: string) {
  const cleaned = fontSans.trim().slice(0, 200);
  savePrefs({ fontSans: cleaned });
  usePrefs.setState({ fontSans: cleaned });
  applyTheme();
}

export function setFontMono(fontMono: string) {
  const cleaned = fontMono.trim().slice(0, 200);
  savePrefs({ fontMono: cleaned });
  usePrefs.setState({ fontMono: cleaned });
  applyTheme();
}

export function setCodeWrap(codeWrap: boolean) {
  savePrefs({ codeWrap });
  usePrefs.setState({ codeWrap });
  setAppearanceFlag("codeWrap", codeWrap);
}

export function setSidebarWidth(width: number) {
  const sidebarWidth = clampSidebarWidth(width);
  savePrefs({ sidebarWidth });
  usePrefs.setState({ sidebarWidth });
  if (typeof document !== "undefined") {
    document.documentElement.style.setProperty("--sidebar-width", `${sidebarWidth}px`);
  }
}

export function setUiZoom(zoom: number) {
  const uiZoom = clampUiZoom(zoom);
  savePrefs({ uiZoom });
  usePrefs.setState({ uiZoom });
  void setDesktopZoom(uiZoom);
}

export function getStoredUnreadCompleted(): Record<string, boolean> {
  return sanitizeUnreadCompleted(data.unreadCompleted);
}

export function saveUnreadCompleted(unreadCompleted: Record<string, boolean>) {
  savePrefs({ unreadCompleted: sanitizeUnreadCompleted(unreadCompleted) });
}

export function setChatWidth(chatWidth: ChatWidth) {
  savePrefs({ chatWidth });
  usePrefs.setState({ chatWidth });
  document.documentElement.style.setProperty("--chat-content-max-width", CHAT_MAX_WIDTHS[chatWidth]);
}

export function setPaperGrain(paperGrain: boolean) {
  savePrefs({ paperGrain });
  usePrefs.setState({ paperGrain });
  setAppearanceFlag("paperGrain", paperGrain);
}

export function applyLanguage() {
  if (typeof document === "undefined") return;
  document.documentElement.lang = htmlLangTag(resolvedLanguage(usePrefs.getState().language));
}

export function setLanguage(language: LanguagePref) {
  const normalized = normalizeLanguagePref(language) ?? "system";
  savePrefs({ language: normalized });
  usePrefs.setState({ language: normalized });
  applyLanguage();
}

export function resolvedLanguage(pref: LanguagePref): Locale {
  if (typeof pref === "string" && pref !== "system") return normalizeLocale(pref) ?? "en";
  const candidates =
    typeof navigator !== "undefined"
      ? (navigator.languages && navigator.languages.length > 0 ? navigator.languages : [navigator.language])
      : [];
  for (const tag of candidates) {
    const matched = normalizeLocale(tag);
    if (matched) return matched;
  }
  return "en";
}

export function setSidebarActivityDays(days: number) {
  const sidebarActivityDays = activityDays(days);
  savePrefs({ sidebarActivityDays });
  usePrefs.setState({ sidebarActivityDays });
}

export function setHideDisabledAgentHistory(hideDisabledAgentHistory: boolean) {
  savePrefs({ hideDisabledAgentHistory });
  usePrefs.setState({ hideDisabledAgentHistory });
}

export function setSidebarCollapsed(sidebarCollapsed: boolean) {
  savePrefs({ sidebarCollapsed });
  usePrefs.setState({ sidebarCollapsed });
}

export function setSidebarScope(sidebarScope: SidebarScope) {
  savePrefs({ sidebarScope }, true);
  usePrefs.setState({ sidebarScope });
}

export function setSidebarOrder(sidebarOrder: SidebarOrder) {
  savePrefs({ sidebarOrder });
  usePrefs.setState({ sidebarOrder });
}

export function setSidebarGroupOpen(key: string, open: boolean) {
  const sidebarGroupsOpen = { ...usePrefs.getState().sidebarGroupsOpen, [key]: open };
  savePrefs({ sidebarGroupsOpen });
  usePrefs.setState({ sidebarGroupsOpen });
}

export function setDrawerWidth(width: number) {
  const drawerWidth = clampDrawerWidth(width);
  savePrefs({ drawerWidth });
  usePrefs.setState({ drawerWidth });
}

export function setFileTreeWidth(width: number | null) {
  const fileTreeWidth = clampFileTreeWidth(width);
  savePrefs({ fileTreeWidth });
  usePrefs.setState({ fileTreeWidth });
}

export function setWorkspaceChatWidth(width: number | null) {
  const workspaceChatWidth = clampWorkspaceChatWidth(width);
  savePrefs({ workspaceChatWidth });
  usePrefs.setState({ workspaceChatWidth });
}

export function setGitSideWidth(pane: "gitTreeWidth" | "gitCommitWidth", width: number | null) {
  const value = clampFileTreeWidth(width);
  savePrefs({ [pane]: value });
  usePrefs.setState({ [pane]: value });
}

export function setBlameWidth(width: number | null) {
  const blameWidth = clampBlameWidth(width);
  savePrefs({ blameWidth });
  usePrefs.setState({ blameWidth });
}

export function setSshSessionList(sshSessionList: boolean) {
  savePrefs({ sshSessionList });
  usePrefs.setState({ sshSessionList });
}

export function setBypassMemoryScope(bypassMemoryScope: BypassMemoryScope) {
  savePrefs({ bypassMemoryScope });
  usePrefs.setState({ bypassMemoryScope });
}

export function setComposerShowLimits(composerShowLimits: boolean) {
  savePrefs({ composerShowLimits });
  usePrefs.setState({ composerShowLimits });
}

export function setComposerShowContext(composerShowContext: boolean) {
  savePrefs({ composerShowContext });
  usePrefs.setState({ composerShowContext });
}

export function setRunningSendMode(runningSendMode: ThreadSendMode) {
  savePrefs({ runningSendMode }, true);
  usePrefs.setState({ runningSendMode });
}

export function setUsageDisplay(usageDisplay: UsageDisplay) {
  savePrefs({ usageDisplay });
  usePrefs.setState({ usageDisplay });
}

function normCwd(cwd: string | null | undefined) {
  return cwd ? cwd.replace(/^\\\\\?\\/, "").replace(/[\\/]+$/, "").toLowerCase() : null;
}

/** Resolves remembered overrides for an agent against its currently reported options. */
export function resolveSavedAgentOptions(
  agentId: string,
  cwd: string | null,
  options: { id: string; category: string; currentValue: string; choices: { value: string; danger: boolean }[] }[],
  scope: BypassMemoryScope,
): Record<string, string> {
  const memory = data.agentOptions?.[agentId];
  if (!memory) return {};
  const out: Record<string, string> = {};
  const valid = (option: (typeof options)[number], value: string | undefined) =>
    !!value && option.choices.some((choice) => choice.value === value);

  const modelOption = options.find((option) => option.category === "model");
  let activeModel = modelOption?.currentValue ?? "";
  if (modelOption) {
    const savedModel = memory.model ?? memory.options?.[modelOption.id];
    if (valid(modelOption, savedModel) && savedModel !== modelOption.currentValue) {
      out[modelOption.id] = savedModel!;
      activeModel = savedModel!;
    }
  }

  const projectKey = normCwd(cwd);
  const dangerSource = scope === "global" ? memory.danger : projectKey ? memory.dangerByProject?.[projectKey] : undefined;
  for (const option of options) {
    if (option.category === "model") continue;
    let candidate: string | undefined;
    if (option.category === "thought_level" && activeModel) {
      candidate = memory.byModel?.[activeModel]?.[option.id];
    }
    if (!candidate) {
      candidate = dangerSource?.[option.id] ?? memory.options?.[option.id];
    }
    if (!valid(option, candidate) || candidate === option.currentValue) continue;
    const choice = option.choices.find((entry) => entry.value === candidate);
    if (choice?.danger && dangerSource?.[option.id] !== candidate) continue;
    out[option.id] = candidate!;
  }
  return out;
}

/** Saves an explicit user option change (or removes it when restored to the agent's default). */
export function rememberAgentOption(
  agentId: string,
  cwd: string | null,
  option: { id: string; category: string; choices: { value: string; danger: boolean }[] },
  value: string,
  defaultValue: string | undefined,
  activeModel: string | undefined,
  scope: BypassMemoryScope,
) {
  const all = { ...(data.agentOptions ?? {}) };
  const prev = all[agentId] ?? {};
  const next: AgentOptionMemory = {
    model: prev.model,
    options: { ...(prev.options ?? {}) },
    byModel: { ...(prev.byModel ?? {}) },
    danger: { ...(prev.danger ?? {}) },
    dangerByProject: { ...(prev.dangerByProject ?? {}) },
  };
  const isDefault = option.category !== "mode" && value === defaultValue;
  if (option.category === "model") next.model = isDefault ? undefined : value;
  const choice = option.choices.find((entry) => entry.value === value);
  const projectKey = normCwd(cwd);

  if (option.category === "thought_level" && activeModel) {
    const map = { ...(next.byModel![activeModel] ?? {}) };
    if (isDefault) delete map[option.id];
    else map[option.id] = value;
    if (Object.keys(map).length === 0) delete next.byModel![activeModel];
    else next.byModel![activeModel] = map;
  } else if (choice?.danger) {
    delete next.options![option.id];
    if (scope === "global") {
      if (isDefault) delete next.danger![option.id];
      else next.danger![option.id] = value;
    } else if (projectKey) {
      const map = { ...(next.dangerByProject![projectKey] ?? {}) };
      if (isDefault) delete map[option.id];
      else map[option.id] = value;
      if (Object.keys(map).length === 0) delete next.dangerByProject![projectKey];
      else next.dangerByProject![projectKey] = map;
    }
  } else {
    // Switching away from a danger mode clears any stored danger override for this option.
    delete next.danger![option.id];
    if (projectKey && next.dangerByProject![projectKey]) {
      const map = { ...next.dangerByProject![projectKey] };
      delete map[option.id];
      if (Object.keys(map).length === 0) delete next.dangerByProject![projectKey];
      else next.dangerByProject![projectKey] = map;
    }
    if (isDefault) delete next.options![option.id];
    else next.options![option.id] = value;
  }

  all[agentId] = next;
  savePrefs({ agentOptions: all });
}
