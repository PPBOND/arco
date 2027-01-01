import { CheckIcon, CodeIcon, CopyIcon, ExternalLinkIcon, EyeIcon, FolderOpenIcon } from "~/components/icons";
import { type Token, type Tokens } from "marked";
import { createContext, Fragment, memo, type MouseEvent, type ReactNode, use, useEffect, useMemo, useRef, useState } from "react";
import { useT } from "~/i18n";
import { cn, copyText } from "~/lib/utils";
import { basename, HOME_PATH, isAbsolutePath, normalizePathKey, relativeToCwd, UNC_PATH, WINDOWS_ABSOLUTE } from "~/lib/format";
import { languageLabel } from "~/lib/languages";
import type { StreamText } from "~/state/liveText";
import { actions, useFullAccess, useIsLocalDesktop, useStore } from "~/state/store";
import { toast } from "~/state/toast";
import { ContextMenu, MenuItem, MenuSeparator } from "../ui/overlay";
import { ZoomableImage } from "../ui/ZoomableImage";
import { useImage, useImageSize, useSteadyBelow } from "./inlineImages";
import { splitHighlighted, useHighlighter } from "./highlight";
import { type FileRefToken, isClosedFence, isMathCodeLang, lexMarkdown, walkTokens, type MathRenderFn, type MathToken, tokensContainMath, useMathRenderer } from "./math";
import { useThreadCwd } from "./threadContext";
import { Spinner } from "../ui/primitives";
import type { ReviewPage, ReviewSource, SourceRange } from "./markdownReviewPages";

function reviewAttributes(range?: SourceRange) {
  return range ? { "data-review-start": range[0], "data-review-end": range[1] } : {};
}

const StreamingTail = createContext(false);

function CodeBlock({ code, lang, plain = false, sourceLines }: {
  code: string; lang?: string; plain?: boolean; sourceLines?: number[];
}) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  const highlight = useHighlighter();
  const streaming = use(StreamingTail);
  const html = useMemo(() => plain || streaming ? null : highlight?.(code, lang) ?? null, [highlight, code, lang, plain, streaming]);
  const reviewed = useMemo(() => {
    if (!sourceLines) return undefined;
    const text = code.split("\n");
    if (sourceLines.length < text.length) return undefined;
    const highlighted = html && splitHighlighted(html);
    return text.map((line, index) => ({
      line, number: sourceLines[index]!, html: highlighted && highlighted.length === text.length ? highlighted[index] : undefined,
    }));
  }, [code, html, sourceLines]);
  return (
    <div className="chat-markdown-codeblock group/code relative">
      <div data-review-ui className="flex h-8.5 items-center gap-1.5 ps-3 pe-1.5 text-muted-foreground text-xs">
        <CodeIcon aria-hidden className="size-3.5 shrink-0 opacity-80" />
        <span className="min-w-0 flex-1 truncate font-medium">{languageLabel(lang)}</span>
        <button
          type="button"
          aria-label={t("common.copy")}
          onClick={() => {
            void copyText(code).then(() => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1200);
            });
          }}
          className="inline-flex size-6 items-center justify-center rounded-md opacity-70 hover:bg-accent hover:opacity-100"
        >
          {copied ? <CheckIcon className="size-3.5" /> : <CopyIcon className="size-3.5" />}
        </button>
      </div>
      <pre>{reviewed ? <code>{reviewed.map(({ line, number, html }, index) => (
        <Fragment key={index}>
          {html === undefined ? <span {...reviewAttributes([number, number])}>{line}</span>
            : <span {...reviewAttributes([number, number])} dangerouslySetInnerHTML={{ __html: html }} />}
          {index < reviewed.length - 1 ? "\n" : null}
        </Fragment>
      ))}</code> : html ? <code dangerouslySetInnerHTML={{ __html: html }} /> : <code>{code}</code>}</pre>
    </div>
  );
}

function safeHref(href: string) {
  return /^(https?:|mailto:|#)/i.test(href) ? href : undefined;
}

interface FileTarget {
  path: string;
  line?: number;
}

const LINE_SUFFIX = /(?:#L(\d+)(?:C\d+)?(?:-L?\d+(?:C\d+)?)?|:(\d+)(?::\d+)?(?:-\d+)?)$/;
const UNIX_ROOTS = new Set(["Users", "home", "usr", "opt", "etc", "var", "tmp", "private", "Volumes", "mnt", "root", "srv", "Applications", "Library", "nix", "bin", "sbin"]);
const DOMAIN_LIKE = /^(?:www\.|[\w-]+\.(?:com|org|net|io|dev|ai|app|co|sh)$)/i;
const RELATIVE_SEGMENT = /^[\w@.+\-()[\]]+$/;
const NO_PREVIEW = /\.(?:exe|msi|dll|dmg|appimage|so|dylib|pkg|deb|rpm|iso|zip|7z|gz|tar|rar)$/i;
const RASTER_IMAGE = /\.(?:png|jpe?g|gif|webp)$/i;

function splitLine(value: string): FileTarget {
  const match = LINE_SUFFIX.exec(value);
  if (!match || match.index === 0) return { path: value };
  const line = Number(match[1] ?? match[2]);
  const path = value.slice(0, match.index);
  return line > 0 ? { path, line } : { path };
}

function hasExtension(name: string) {
  const ext = /\.([A-Za-z0-9]{1,12})$/.exec(name);
  return !!ext && /[A-Za-z]/.test(ext[1]!);
}

function safeDecode(value: string) {
  try {
    return decodeURIComponent(value);
  } catch {
    return value;
  }
}

/** A workspace-relative path that is clearly a file: separators, plain segments, a real extension. */
function isRelativeFile(path: string) {
  if (!/[\\/]/.test(path) || /^[@\-~]/.test(path)) return false;
  const segments = path.replace(/^\.{1,2}[\\/]/, "").split(/[\\/]/);
  if (segments.some((segment) => !RELATIVE_SEGMENT.test(segment))) return false;
  return hasExtension(segments.at(-1)!) && !DOMAIN_LIKE.test(segments[0]!);
}

/** An inline code span that names a local file or folder, with an optional `:line[:col]`. */
function codePath(text: string, hasCwd: boolean): FileTarget | null {
  const raw = text.trim();
  if (!raw || raw.length > 400 || /[\n<>"|*?`$]/.test(raw) || /^[a-z][a-z0-9+.-]*:\/\//i.test(raw)) return null;
  const target = splitLine(raw);
  const path = target.path;
  if (WINDOWS_ABSOLUTE.test(path) || UNC_PATH.test(path)) return path.length > 3 && !/\s-/.test(path) ? target : null;
  if (/\s/.test(path)) return null;
  if (HOME_PATH.test(path)) return target;
  if (path.startsWith("/")) {
    const segments = path.split("/").filter(Boolean);
    if (segments.length < 2) return null;
    return hasExtension(segments.at(-1)!) || UNIX_ROOTS.has(segments[0]!) ? target : null;
  }
  return hasCwd && isRelativeFile(path) ? target : null;
}

/** A Markdown link target that points at a local file: `file://` URLs or scheme-less paths. */
export function linkPath(href: string, hasCwd: boolean): FileTarget | null {
  const raw = href.trim();
  if (!raw || raw.startsWith("#") || raw.startsWith("//")) return null;
  if (/^file:/i.test(raw)) {
    let rest = raw.slice(5);
    let fragment = "";
    const hash = rest.indexOf("#");
    if (hash >= 0) {
      fragment = rest.slice(hash);
      rest = rest.slice(0, hash);
    }
    rest = rest.replace(/\?.*$/, "");
    if (rest.startsWith("//")) {
      rest = rest.slice(2);
      const slash = rest.indexOf("/");
      const host = slash < 0 ? rest : rest.slice(0, slash);
      const tail = slash < 0 ? "" : rest.slice(slash);
      rest = !host || host.toLowerCase() === "localhost" ? tail : `//${host}${tail}`;
    }
    let path = safeDecode(rest);
    if (/^\/[A-Za-z]:(?:[\\/]|$)/.test(path)) path = path.slice(1).replace(/\//g, "\\");
    else if (path.startsWith("//")) path = path.replace(/\//g, "\\");
    if (!path || path === "/") return null;
    const target = splitLine(/^#L\d/.test(fragment) ? path + fragment : path);
    return target.path ? target : null;
  }
  if (/^[a-z][a-z0-9+.-]*:/i.test(raw) && !WINDOWS_ABSOLUTE.test(raw)) return null;
  const target = splitLine(safeDecode(raw));
  if (isAbsolutePath(target.path)) return target.path.length > 1 ? target : null;
  if (!hasCwd) return null;
  const segments = target.path.replace(/^\.{1,2}[\\/]/, "").split(/[\\/]/);
  const last = segments.at(-1) ?? "";
  return hasExtension(last) || (segments.length > 1 && segments.slice(0, last ? undefined : -1).every((s) => RELATIVE_SEGMENT.test(s)))
    ? target
    : null;
}

function resolveHome(path: string, home: string | undefined) {
  if (!home || !/^~(?=[\\/]|$)/.test(path)) return path;
  const separator = home.includes("\\") ? "\\" : "/";
  return home.replace(/[\\/]+$/, "") + path.slice(1).replace(/[\\/]/g, separator);
}

/** Off for text that does not come from the user's own threads, such as release notes. */
const FileRefsContext = createContext(true);

function FileRef({ target, variant, children }: { target: FileTarget; variant: "code" | "link"; children: ReactNode }) {
  if (!use(FileRefsContext)) return <>{children}</>;
  return (
    <ActiveFileRef target={target} variant={variant}>
      {children}
    </ActiveFileRef>
  );
}

function ActiveFileRef({ target, variant, children }: { target: FileTarget; variant: "code" | "link"; children: ReactNode }) {
  const t = useT();
  const local = useIsLocalDesktop();
  const opens = useFullAccess();
  const cwd = useThreadCwd();
  const home = useStore((s) => s.app?.homeDir);
  const label = target.line ? `${target.path}:${target.line}` : target.path;
  const className = cn("chat-file-ref", variant === "link" && "chat-file-ref-link");
  const copy = () => void copyText(target.path).then(() => toast.success(t("common.copied")));
  const previewable = !NO_PREVIEW.test(target.path);
  const isSelecting = (event: MouseEvent) => {
    const selection = window.getSelection();
    return event.detail > 0 && !!selection && !selection.isCollapsed && selection.containsNode(event.currentTarget, true);
  };
  if (!opens) {
    const preview = !!cwd && previewable && !isAbsolutePath(target.path);
    return (
      <button
        type="button"
        title={label}
        className={className}
        onClick={(event) => {
          if (isSelecting(event)) return;
          if (preview && cwd) actions.openPreviewDrawer(cwd, target.path, target.line);
          else copy();
        }}
      >
        {children}
      </button>
    );
  }
  const path = resolveHome(target.path, home);
  const openCwd = isAbsolutePath(target.path) ? "" : (cwd ?? "");
  const directory = /[\\/]$/.test(target.path);
  /** A network path is only touched from the menu, where its full address is shown. */
  const network = /^[\\/]{2}/.test(path);
  const name = target.path.replace(/[\\/]+$/, "").split(/[\\/]/).at(-1) ?? "";
  const preview = () => {
    const root = normalizePathKey(cwd);
    const prefix = root.endsWith("/") ? root : `${root}/`;
    const absolute = normalizePathKey(path);
    if (cwd && isAbsolutePath(path) && absolute.startsWith(prefix)) {
      const suffix = absolute.slice(prefix.length);
      const parts = WINDOWS_ABSOLUTE.test(path) || UNC_PATH.test(path) ? path.split(/[\\/]/) : path.split("/");
      const relative = parts.slice(-suffix.split("/").length).join("/");
      actions.openPreviewDrawer(cwd, relative, target.line);
    } else {
      actions.openPreviewDrawer(openCwd, path, target.line);
    }
  };
  const reveal = () => void actions.openExternal(openCwd, "folder", path);
  const edit = () => void actions.openExternal(openCwd, "editor", path, target.line);
  const open = (event: MouseEvent) => {
    if (isSelecting(event)) return;
    if (network) copy();
    else if (previewable && (event.ctrlKey || event.metaKey)) edit();
    else if (previewable && !directory && hasExtension(name)) preview();
    // On another device the menu offers what opens on the host's screen.
    else if (local) reveal();
    else copy();
  };
  return (
    <ContextMenu
      className="max-w-[min(24rem,calc(100vw-2rem))]"
      content={() => (
        <>
          <div title={label} dir="rtl" className="truncate px-2 pt-1 pb-1.5 text-left font-mono text-2xs text-muted-foreground">
            <bdi>{label}</bdi>
          </div>
          {previewable && !directory ? (
            <MenuItem onClick={preview}>
              <EyeIcon />
              {t("open.preview")}
            </MenuItem>
          ) : null}
          {previewable ? (
            <MenuItem onClick={edit}>
              <CodeIcon />
              {t("open.editor")}
            </MenuItem>
          ) : null}
          <MenuItem onClick={reveal}>
            <FolderOpenIcon />
            {t("open.reveal")}
          </MenuItem>
          <MenuSeparator />
          <MenuItem onClick={copy}>
            <CopyIcon />
            {t("open.copyFilePath")}
          </MenuItem>
        </>
      )}
    >
      <button type="button" title={label} className={className} onClick={open}>
        {children}
      </button>
    </ContextMenu>
  );
}

/** Opens in the system browser; right-click offers the same and copying the address. */
function WebLink({ href, children }: { href: string; children: ReactNode }) {
  const t = useT();
  const copy = () => void copyText(href).then(() => toast.success(t("common.copied")));
  return (
    <ContextMenu
      content={() => (
        <>
          <MenuItem onClick={() => window.open(href, "_blank", "noopener,noreferrer")}>
            <ExternalLinkIcon />
            {t("open.browser")}
          </MenuItem>
          <MenuItem onClick={copy}>
            <CopyIcon />
            {t("open.copyLink")}
          </MenuItem>
        </>
      )}
    >
      <a href={href} title={href} target="_blank" rel="noreferrer noopener">
        {children}
      </a>
    </ContextMenu>
  );
}

function InlineCode({ text }: { text: string }) {
  const cwd = useThreadCwd();
  const target = useMemo(() => codePath(text, !!cwd), [text, cwd]);
  return target ? (
    <FileRef target={target} variant="code">
      <code>{text}</code>
    </FileRef>
  ) : (
    <code>{text}</code>
  );
}

function LocalLink({ href, text, children }: { href: string; text: string; children: ReactNode }) {
  const cwd = useThreadCwd();
  const target = useMemo(() => linkPath(href, !!cwd), [href, cwd]);
  return target ? (
    <FileRef target={target} variant="link">
      {children}
    </FileRef>
  ) : (
    <code>{text}</code>
  );
}

/** A link extracted from an archived report follows the same checks as an inline chat link. */
export function ReportLink({ href }: { href: string }) {
  return /^https?:\/\//i.test(href)
    ? <WebLink href={href}>{href}</WebLink>
    : <LocalLink href={href} text={href}>{href}</LocalLink>;
}

function WorkspaceImage({ cwd, path, alt }: { cwd: string; path: string; alt: string }) {
  const source = useMemo(() => ({ cwd, path, tool: false }), [cwd, path]);
  const { anchor, image } = useImage<HTMLSpanElement>(source, "shown");
  const size = useImageSize(source);
  useSteadyBelow(anchor);
  if (image === null) return null;
  // As large as it is, but no wider than the text and no taller than 18rem. It has this room from the
  // start, so that nothing moves when it arrives.
  const room = size && { width: `min(100%, ${size[0]}px, ${(18 * size[0]) / size[1]}rem)`, aspectRatio: `${size[0]} / ${size[1]}` };
  return <span ref={anchor} style={room} className={cn("block", room ? "my-2 rounded-lg" : "min-h-px", room && !image && "bg-muted")}>
    {image ? <ZoomableImage src={image.src} fullSize={image.fullSize} whole={source} alt={alt} trigger={cn("block rounded-lg", room && "size-full")}
      className={cn("rounded-lg border object-contain", room ? "block size-full" : "my-2 max-h-72 max-w-full")} /> : null}
  </span>;
}

type PictureToken = Tokens.Link | Tokens.Image;

/** The pictures that `candidates` name, each once, with the folder their paths go from. */
function namedPictures(candidates: readonly PictureToken[], cwd: string | null) {
  const root = cwd?.replace(/^\\\\\?\\(?=[A-Za-z]:[\\/])/, "") ?? "";
  const windows = WINDOWS_ABSOLUTE.test(root);
  const paths = new Map<string, string>();
  for (const { href, text } of candidates) {
    const target = linkPath(href, !!root);
    if (!target || !RASTER_IMAGE.test(target.path)) continue;
    const prefix = root.replace(/\/$/, "") + "/";
    const raw = windows ? target.path.replace(/^(?:\/|\\\\\?\\)(?=[A-Za-z]:[\\/])/, "") : target.path;
    if (/^[\\/]{2}/.test(raw)) continue;
    const path = (windows ? relativeToCwd(raw, root) : root && raw.startsWith(prefix) ? raw.slice(prefix.length) : raw).replace(/^\.\//, "");
    if ((!isAbsolutePath(path) && (!root || /^[\\/]{2}/.test(root))) || (/^[A-Za-z]:/.test(path) && !WINDOWS_ABSOLUTE.test(path))) continue;
    if (!paths.has(path)) paths.set(path, decode(text) || basename(path));
  }
  return { root, paths };
}

function WorkspaceImagePreviews({ candidates }: { candidates: readonly PictureToken[] }) {
  const { root, paths } = namedPictures(candidates, useThreadCwd());
  return [...paths].map(([path, alt]) => <WorkspaceImage key={JSON.stringify([root, path])} cwd={root} path={path} alt={alt} />);
}

function pictureTokens(tokens: Token[]) {
  const candidates: PictureToken[] = [];
  walkTokens(tokens, (token) => {
    if (token.type === "link" || token.type === "image") candidates.push(token as PictureToken);
  });
  return candidates;
}

function workspaceImagePreviews(tokens: Token[]) {
  const candidates = pictureTokens(tokens);
  return candidates.length ? <WorkspaceImagePreviews candidates={candidates} /> : null;
}

/** The pictures that a reply shows below its text, in the order they come. */
export function replyPictures(text: string, cwd: string | null) {
  if (!/\.(?:png|jpe?g|gif|webp)\b/i.test(text)) return [];
  const { root, paths } = namedPictures(pictureTokens(lexMarkdown(text)), cwd);
  return [...paths].map(([path, alt]) => ({ source: { cwd: root, path, tool: false }, alt }));
}

function TagFileRef({ path, line, endLine }: { path: string; line?: number; endLine?: number }) {
  const cwd = useThreadCwd();
  const target = useMemo<FileTarget | null>(() => {
    const trimmed = path.trim();
    if (!trimmed || trimmed.length > 400) return null;
    if (/^file:/i.test(trimmed)) {
      const fromUrl = linkPath(trimmed, !!cwd);
      return fromUrl ? (line ? { path: fromUrl.path, line } : fromUrl) : null;
    }
    if (/^[a-z][a-z0-9+.-]*:/i.test(trimmed) && !WINDOWS_ABSOLUTE.test(trimmed)) return null;
    if (isAbsolutePath(trimmed)) return trimmed.length > 1 ? { path: trimmed, ...(line ? { line } : {}) } : null;
    if (!cwd || /(?:^|[\\/])\.\.(?:[\\/]|$)/.test(trimmed)) return null;
    return { path: trimmed, ...(line ? { line } : {}) };
  }, [path, line, cwd]);
  const base = path.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || path;
  const label = line ? (endLine ? `${base}:${line}-${endLine}` : `${base}:${line}`) : base;
  return target ? (
    <FileRef target={target} variant="code">
      <code>{label}</code>
    </FileRef>
  ) : (
    <code>{label}</code>
  );
}

function MathView({ tex, raw, display, renderMath }: { tex: string; raw: string; display: boolean; renderMath: MathRenderFn | null }) {
  const html = useMemo(() => (renderMath ? renderMath(tex, display) : null), [renderMath, tex, display]);
  if (!html) {
    return display ? <pre className="chat-math-fallback">{raw}</pre> : <span>{raw}</span>;
  }
  return (
    <span className={display ? "chat-math-block" : "chat-math-inline"}>
      <span className="chat-math-source">{raw}</span>
      <span className="chat-math-render" aria-hidden="true" dangerouslySetInnerHTML={{ __html: html }} />
    </span>
  );
}

function inline(tokens: Token[] | undefined, renderMath: MathRenderFn | null, keyPrefix = "", plain = false): ReactNode {
  if (!tokens) return null;
  return tokens.map((token, index) => {
    const key = `${keyPrefix}${index}`;
    const range = (token as Token & ReviewSource).reviewRange;
    const node = inlineContent(token, renderMath, key, plain);
    return range && token.type !== "br" ? <span key={key} {...reviewAttributes(range)}>{node}</span> : node;
  });
}

function inlineContent(token: Token, renderMath: MathRenderFn | null, key: string, plain: boolean): ReactNode {
    switch (token.type) {
      case "text":
        return "tokens" in token && token.tokens ? <Fragment key={key}>{inline(token.tokens, renderMath, `${key}.`, plain)}</Fragment> : <Fragment key={key}>{decode(token.text)}</Fragment>;
      case "escape":
        return <Fragment key={key}>{decode(token.text)}</Fragment>;
      case "strong":
        return <strong key={key}>{inline((token as Tokens.Strong).tokens, renderMath, `${key}.`, plain)}</strong>;
      case "em":
        return <em key={key}>{inline((token as Tokens.Em).tokens, renderMath, `${key}.`, plain)}</em>;
      case "del":
        return <del key={key}>{inline((token as Tokens.Del).tokens, renderMath, `${key}.`, plain)}</del>;
      case "codespan":
        return plain ? <code key={key}>{decode(token.text)}</code> : <InlineCode key={key} text={decode(token.text)} />;
      case "fileRef": {
        const ref = token as FileRefToken;
        return plain ? <code key={key}>{ref.path}</code> : <TagFileRef key={key} path={ref.path} line={ref.line} endLine={ref.endLine} />;
      }
      case "math": {
        const math = token as MathToken;
        return <MathView key={key} tex={math.text} raw={math.raw} display={math.display} renderMath={renderMath} />;
      }
      case "br":
        return <br key={key} />;
      case "link": {
        const link = token as Tokens.Link;
        const href = safeHref(link.href);
        if (href?.startsWith("#")) {
          return (
            <a key={key} href={href}>
              {inline(link.tokens, renderMath, `${key}.`, true)}
            </a>
          );
        }
        if (href) {
          return (
            <WebLink key={key} href={href}>
              {inline(link.tokens, renderMath, `${key}.`, true)}
            </WebLink>
          );
        }
        if (plain) return <code key={key}>{link.text}</code>;
        return (
          <LocalLink key={key} href={link.href} text={link.text}>
            {inline(link.tokens, renderMath, `${key}.`, true)}
          </LocalLink>
        );
      }
      case "image": {
        const image = token as Tokens.Image;
        const label = image.text || image.href;
        return !plain && !safeHref(image.href) && RASTER_IMAGE.test(image.href)
          ? <LocalLink key={key} href={image.href} text={label}>{label}</LocalLink>
          : <span key={key} className="text-muted-foreground">[{label}]</span>;
      }
      case "html":
        return <Fragment key={key}>{token.raw}</Fragment>;
      // The list item draws its own box.
      case "checkbox":
        return null;
      default:
        return <Fragment key={key}>{token.raw}</Fragment>;
    }
}

const entities: Record<string, string> = { "&amp;": "&", "&lt;": "<", "&gt;": ">", "&quot;": '"', "&#39;": "'" };
function decode(text: string) {
  return text.replace(/&(amp|lt|gt|quot|#39);/g, (match) => entities[match] ?? match);
}

function blocks(tokens: Token[], renderMath: MathRenderFn | null, keyPrefix = "", previewImages = false): ReactNode {
  return tokens.map((token, index) => {
    const key = `${keyPrefix}${index}`;
    switch (token.type) {
      case "space":
      case "def":
      case "checkbox":
        return null;
      case "paragraph": {
        const children = (token as Tokens.Paragraph).tokens;
        return <Fragment key={key}>
          <p>{inline(children, renderMath, `${key}.`)}</p>
          {previewImages ? workspaceImagePreviews(children) : null}
        </Fragment>;
      }
      case "heading": {
        const heading = token as Tokens.Heading;
        const Tag = `h${Math.min(6, heading.depth + 1)}` as "h2";
        return <Fragment key={key}>
          <Tag>{inline(heading.tokens, renderMath, `${key}.`)}</Tag>
          {previewImages ? workspaceImagePreviews(heading.tokens) : null}
        </Fragment>;
      }
      case "math": {
        const math = token as MathToken;
        return (
          <div key={key} className="my-2.5">
            <MathView tex={math.text} raw={math.raw.trim()} display renderMath={renderMath} />
          </div>
        );
      }
      case "code": {
        const code = token as Tokens.Code & ReviewSource & { reviewPlain?: true };
        const lang = code.lang?.trim().split(/\s/)[0];
        if (isMathCodeLang(code.lang) && isClosedFence(token.raw)) {
          return (
            <div key={key} className="my-2.5">
              <MathView tex={code.text.trim()} raw={token.raw.replace(/\r?\n$/, "")} display renderMath={renderMath} />
            </div>
          );
        }
        return <CodeBlock key={key} code={code.text} lang={lang} plain={code.reviewPlain} sourceLines={code.reviewCodeLines} />;
      }
      case "blockquote":
        return <blockquote key={key}>{blocks((token as Tokens.Blockquote).tokens, renderMath, `${key}.`, previewImages)}</blockquote>;
      case "hr":
        return <hr key={key} />;
      case "list": {
        const list = token as Tokens.List;
        const items = list.items.map((item, itemIndex) => (
          <li key={itemIndex} {...reviewAttributes((item as Tokens.ListItem & ReviewSource).reviewRange)} className={item.task ? "task-list-item" : undefined}>
            {item.task ? <input type="checkbox" checked={!!item.checked} readOnly /> : null}
            {item.loose ? blocks(item.tokens, renderMath, `${key}.${itemIndex}.`, previewImages) : listItemInline(item.tokens, renderMath, `${key}.${itemIndex}.`, previewImages)}
          </li>
        ));
        return list.ordered ? (
          <ol key={key} start={list.start === "" ? undefined : Number(list.start)}>
            {items}
          </ol>
        ) : (
          <ul key={key}>{items}</ul>
        );
      }
      case "table": {
        const table = token as Tokens.Table & ReviewSource;
        const rowAttributes = (index: number) => {
          const line = table.reviewTableLines?.[index];
          return reviewAttributes(line ? [line, line] : undefined);
        };
        return (
          <div key={key} className="chat-markdown-table">
            <table>
              <thead>
                <tr {...rowAttributes(0)}>
                  {table.header.map((cell, cellIndex) => (
                    <th key={cellIndex} style={{ textAlign: cell.align ?? undefined }}>
                      {inline(cell.tokens, renderMath)}
                      {previewImages ? workspaceImagePreviews(cell.tokens) : null}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {table.rows.map((row, rowIndex) => (
                  <tr key={rowIndex} {...rowAttributes(rowIndex + 1)}>
                    {row.map((cell, cellIndex) => (
                      <td key={cellIndex} style={{ textAlign: cell.align ?? undefined }}>
                        {inline(cell.tokens, renderMath)}
                        {previewImages ? workspaceImagePreviews(cell.tokens) : null}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
      }
      case "html":
        return <p key={key}>{token.raw}</p>;
      case "text": {
        const text = token as Tokens.Text;
        return <Fragment key={key}>
          <p>{text.tokens ? inline(text.tokens, renderMath, `${key}.`) : decode(text.text)}</p>
          {previewImages && text.tokens ? workspaceImagePreviews(text.tokens) : null}
        </Fragment>;
      }
      default:
        return <p key={key}>{token.raw}</p>;
    }
  });
}

function listItemInline(tokens: Token[], renderMath: MathRenderFn | null, keyPrefix: string, previewImages: boolean): ReactNode {
  return tokens.map((token, index) => {
    if (token.type === "text") {
      const text = token as Tokens.Text;
      return <Fragment key={index}>
        {text.tokens ? inline(text.tokens, renderMath, `${keyPrefix}${index}.`) : decode(text.text)}
        {previewImages && text.tokens ? workspaceImagePreviews(text.tokens) : null}
      </Fragment>;
    }
    return <Fragment key={index}>{blocks([token], renderMath, `${keyPrefix}${index}.`, previewImages)}</Fragment>;
  });
}

type BlockReview = {
  page: number;
  wrap: (block: ReactNode, start: number, end: number, key: number) => ReactNode;
  footer: (pages: number) => ReactNode;
};

export function ReviewMarkdown({ text, review, visible }: { text: string; review: BlockReview; visible: boolean }) {
  const t = useT();
  const [started, setStarted] = useState(visible);
  const [result, setResult] = useState<ReviewPage>();
  const [failed, setFailed] = useState(false);
  const worker = useRef<Worker | null>(null);
  const requested = useRef(review.page);
  requested.current = review.page;
  useEffect(() => {
    if (visible) setStarted(true);
  }, [visible]);
  useEffect(() => {
    if (!started) return;
    setResult(undefined);
    setFailed(false);
    const parser = new Worker(new URL("./markdownReview.worker.ts", import.meta.url), { type: "module" });
    worker.current = parser;
    parser.onmessage = ({ data }: MessageEvent<ReviewPage>) => {
      if (data.page === requested.current) setResult(data);
    };
    parser.onerror = () => setFailed(true);
    parser.postMessage({ text });
    return () => {
      worker.current = null;
      parser.terminate();
    };
  }, [started, text]);
  useEffect(() => {
    worker.current?.postMessage({ page: review.page });
  }, [started, review.page, text]);
  const hasMath = useMemo(() => result?.blocks.some(({ token }) => tokensContainMath([token])) ?? false, [result]);
  const renderMath = useMathRenderer(hasMath);
  const rendered = useMemo(() => visible ? result?.blocks.map(({ token, start, end }) => ({
    block: blocks([token], renderMath), start, end,
  })) : undefined, [visible, result, renderMath]);
  if (!visible) return null;
  if (failed) return <p role="alert" className="text-sm text-destructive-foreground">{t("preview.loadFailed")}</p>;
  if (!result || result.page !== review.page) return <Spinner className="mx-auto my-6 text-muted-foreground" />;
  return (
    <>
      <div className="chat-markdown" data-markdown-page={result.page}>
        {rendered?.map(({ block, start, end }, index) => review.wrap(block, start, end, index))}
      </div>
      {review.footer(result.total)}
    </>
  );
}

export const Markdown = memo(function Markdown({ text, className, fileRefs = true, previewImages = false }: {
  text: string; className?: string; fileRefs?: boolean; previewImages?: boolean;
}) {
  const tokens = useMemo(() => lexMarkdown(text), [text]);
  const hasMath = useMemo(() => tokensContainMath(tokens), [tokens]);
  const renderMath = useMathRenderer(hasMath);
  return (
    <FileRefsContext value={fileRefs}>
      <div className={cn("chat-markdown", className)}>{blocks(tokens, renderMath, "", fileRefs && previewImages)}</div>
    </FileRefsContext>
  );
});

const STREAM_BLOCK_SIZE = 4096;

type StreamBranch = {
  view: ReactNode;
  left?: StreamBranch;
  right?: StreamBranch;
};

function appendStreamBlock(branch: StreamBranch | undefined, index: number, capacity: number, view: ReactNode): StreamBranch {
  if (capacity === 1) return { view };
  const half = capacity / 2;
  const left = index < half ? appendStreamBlock(branch?.left, index, half, view) : branch?.left;
  const right = index < half ? branch?.right : appendStreamBlock(branch?.right, index - half, half, view);
  return { left, right, view: <Fragment>{left?.view}{right?.view}</Fragment> };
}

type StreamTail = {
  source: object;
  offset: number;
  seen: number;
  pending: string;
  parts?: readonly string[];
  end: number;
  count: number;
  roots: StreamBranch[];
  rendered: ReactNode[];
};

export function StreamingMarkdown({ text, source, append, className }: {
  text: string; source: object; append?: StreamText; className?: string;
}) {
  const tail = useRef<StreamTail>(undefined);
  if (!tail.current || tail.current.source !== source || tail.current.seen > text.length) {
    tail.current = { source, offset: 0, seen: 0, pending: "", end: 0, count: 0, roots: [], rendered: [] };
  }
  const state = tail.current;
  const nextPart = !append ? -1
    : state.parts === append.parts ? state.end
    : state.seen === 0 ? 0
    : state.seen === append.parts[0]?.length ? 1
    : -1;
  const added = append && nextPart >= 0 ? append.parts.slice(nextPart, append.end).join("") : text.slice(state.seen);
  const pending = state.pending + added;
  state.parts = append?.parts;
  state.end = append?.end ?? 0;
  state.seen = text.length;
  const before = state.count;
  let consumed = 0;
  while (pending.length - consumed > STREAM_BLOCK_SIZE) {
    let piece = pending.slice(consumed, consumed + STREAM_BLOCK_SIZE);
    if (/[\uD800-\uDBFF]$/.test(piece)) piece = piece.slice(0, -1);
    const tokens = lexMarkdown(piece);
    const prefix = tokens.slice(0, -1).map((token) => token.raw).join("");
    const offset = state.offset;
    const formatted = prefix.length >= STREAM_BLOCK_SIZE / 4 && piece.startsWith(prefix);
    const chunk = formatted ? prefix : piece;
    const block = formatted
      ? <Markdown key={offset} text={chunk} />
      : <div key={offset} className="whitespace-pre-wrap break-words">{chunk}</div>;
    // Successive trees have capacities 1, 2, 4, and so on. A sealed block keeps its path
    // within its tree, so appending a block never reparents already rendered text.
    const level = Math.floor(Math.log2(state.count + 1));
    const capacity = 2 ** level;
    state.roots[level] = appendStreamBlock(state.roots[level], state.count - capacity + 1, capacity, block);
    state.count++;
    state.offset += chunk.length;
    consumed += chunk.length;
  }
  state.pending = pending.slice(consumed);
  if (state.count !== before) {
    state.rendered = state.roots.map(({ view }, level) => <Fragment key={level}>{view}</Fragment>);
  }
  return (
    <>
      {state.rendered}
      <StreamingTail key="stream-tail" value={true}>
        <Markdown text={state.pending} className={className} />
      </StreamingTail>
    </>
  );
}
