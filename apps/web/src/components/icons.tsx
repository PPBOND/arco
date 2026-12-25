// Arco's interface icons: Phosphor (regular weight) for everything, and Lucide drawn at Phosphor's
// 1.5 stroke where Phosphor has no matching glyph. Exports keep the Lucide names the app already uses.
// apps/windows-cpui/sync-assets.mjs reads this file to build the native icon table, so the native and
// web interfaces always draw the same glyphs; ImageIcon, ArrowRightIcon and the zoom icons are only
// used by the native app.
import type { ComponentProps, JSX } from "react";
import {
  FileCog,
  FilePen,
  FolderGit2,
  FolderInput,
  GitBranchPlus,
  Slash,
  type LucideIcon,
} from "lucide-react";
import archive from "@phosphor-icons/core/regular/archive.svg?raw";
import play from "@phosphor-icons/core/regular/play.svg?raw";
import treeStructure from "@phosphor-icons/core/regular/tree-structure.svg?raw";
import arrowBendUpLeft from "@phosphor-icons/core/regular/arrow-bend-up-left.svg?raw";
import arrowCircleUp from "@phosphor-icons/core/regular/arrow-circle-up.svg?raw";
import arrowClockwise from "@phosphor-icons/core/regular/arrow-clockwise.svg?raw";
import arrowCounterClockwise from "@phosphor-icons/core/regular/arrow-counter-clockwise.svg?raw";
import arrowDown from "@phosphor-icons/core/regular/arrow-down.svg?raw";
import arrowElbowDownLeft from "@phosphor-icons/core/regular/arrow-elbow-down-left.svg?raw";
import arrowElbowDownRight from "@phosphor-icons/core/regular/arrow-elbow-down-right.svg?raw";
import arrowElbowLeftUp from "@phosphor-icons/core/regular/arrow-elbow-left-up.svg?raw";
import arrowLeft from "@phosphor-icons/core/regular/arrow-left.svg?raw";
import arrowLineDown from "@phosphor-icons/core/regular/arrow-line-down.svg?raw";
import arrowRight from "@phosphor-icons/core/regular/arrow-right.svg?raw";
import arrowSquareOut from "@phosphor-icons/core/regular/arrow-square-out.svg?raw";
import arrowUUpLeft from "@phosphor-icons/core/regular/arrow-u-up-left.svg?raw";
import arrowUp from "@phosphor-icons/core/regular/arrow-up.svg?raw";
import bell from "@phosphor-icons/core/regular/bell.svg?raw";
import boxArrowUp from "@phosphor-icons/core/regular/box-arrow-up.svg?raw";
import bracketsCurly from "@phosphor-icons/core/regular/brackets-curly.svg?raw";
import brain from "@phosphor-icons/core/regular/brain.svg?raw";
import broadcast from "@phosphor-icons/core/regular/broadcast.svg?raw";
import caretDown from "@phosphor-icons/core/regular/caret-down.svg?raw";
import caretLeft from "@phosphor-icons/core/regular/caret-left.svg?raw";
import caretRight from "@phosphor-icons/core/regular/caret-right.svg?raw";
import caretUp from "@phosphor-icons/core/regular/caret-up.svg?raw";
import chartPieSlice from "@phosphor-icons/core/regular/chart-pie-slice.svg?raw";
import chatCenteredText from "@phosphor-icons/core/regular/chat-centered-text.svg?raw";
import chatCircle from "@phosphor-icons/core/regular/chat-circle.svg?raw";
import check from "@phosphor-icons/core/regular/check.svg?raw";
import checkCircle from "@phosphor-icons/core/regular/check-circle.svg?raw";
import checks from "@phosphor-icons/core/regular/checks.svg?raw";
import circleDashed from "@phosphor-icons/core/regular/circle-dashed.svg?raw";
import circleNotch from "@phosphor-icons/core/regular/circle-notch.svg?raw";
import clock from "@phosphor-icons/core/regular/clock.svg?raw";
import clockCounterClockwise from "@phosphor-icons/core/regular/clock-counter-clockwise.svg?raw";
import code from "@phosphor-icons/core/regular/code.svg?raw";
import columns from "@phosphor-icons/core/regular/columns.svg?raw";
import copy from "@phosphor-icons/core/regular/copy.svg?raw";
import deviceMobile from "@phosphor-icons/core/regular/device-mobile.svg?raw";
import dotsThree from "@phosphor-icons/core/regular/dots-three.svg?raw";
import downloadSimple from "@phosphor-icons/core/regular/download-simple.svg?raw";
import eye from "@phosphor-icons/core/regular/eye.svg?raw";
import eyeSlash from "@phosphor-icons/core/regular/eye-slash.svg?raw";
import file from "@phosphor-icons/core/regular/file.svg?raw";
import fileArrowUp from "@phosphor-icons/core/regular/file-arrow-up.svg?raw";
import fileLock from "@phosphor-icons/core/regular/file-lock.svg?raw";
import fileMagnifyingGlass from "@phosphor-icons/core/regular/file-magnifying-glass.svg?raw";
import fileText from "@phosphor-icons/core/regular/file-text.svg?raw";
import folder from "@phosphor-icons/core/regular/folder.svg?raw";
import folderDashed from "@phosphor-icons/core/regular/folder-dashed.svg?raw";
import folderMinus from "@phosphor-icons/core/regular/folder-minus.svg?raw";
import folderOpen from "@phosphor-icons/core/regular/folder-open.svg?raw";
import folderPlus from "@phosphor-icons/core/regular/folder-plus.svg?raw";
import funnelSimple from "@phosphor-icons/core/regular/funnel-simple.svg?raw";
import gauge from "@phosphor-icons/core/regular/gauge.svg?raw";
import gear from "@phosphor-icons/core/regular/gear.svg?raw";
import gitBranch from "@phosphor-icons/core/regular/git-branch.svg?raw";
import gitCommit from "@phosphor-icons/core/regular/git-commit.svg?raw";
import gitDiff from "@phosphor-icons/core/regular/git-diff.svg?raw";
import gitFork from "@phosphor-icons/core/regular/git-fork.svg?raw";
import globe from "@phosphor-icons/core/regular/globe.svg?raw";
import handPalm from "@phosphor-icons/core/regular/hand-palm.svg?raw";
import hardDrive from "@phosphor-icons/core/regular/hard-drive.svg?raw";
import hardDrives from "@phosphor-icons/core/regular/hard-drives.svg?raw";
import image from "@phosphor-icons/core/regular/image.svg?raw";
import info from "@phosphor-icons/core/regular/info.svg?raw";
import key from "@phosphor-icons/core/regular/key.svg?raw";
import lightbulb from "@phosphor-icons/core/regular/lightbulb.svg?raw";
import lightning from "@phosphor-icons/core/regular/lightning.svg?raw";
import listChecks from "@phosphor-icons/core/regular/list-checks.svg?raw";
import lockSimple from "@phosphor-icons/core/regular/lock-simple.svg?raw";
import lockSimpleOpen from "@phosphor-icons/core/regular/lock-simple-open.svg?raw";
import magnifyingGlass from "@phosphor-icons/core/regular/magnifying-glass.svg?raw";
import magnifyingGlassMinus from "@phosphor-icons/core/regular/magnifying-glass-minus.svg?raw";
import magnifyingGlassPlus from "@phosphor-icons/core/regular/magnifying-glass-plus.svg?raw";
import microphone from "@phosphor-icons/core/regular/microphone.svg?raw";
import minus from "@phosphor-icons/core/regular/minus.svg?raw";
import monitor from "@phosphor-icons/core/regular/monitor.svg?raw";
import moon from "@phosphor-icons/core/regular/moon.svg?raw";
import notePencil from "@phosphor-icons/core/regular/note-pencil.svg?raw";
import paintBrush from "@phosphor-icons/core/regular/paint-brush.svg?raw";
import palette from "@phosphor-icons/core/regular/palette.svg?raw";
import paperclip from "@phosphor-icons/core/regular/paperclip.svg?raw";
import password from "@phosphor-icons/core/regular/password.svg?raw";
import pencilSimple from "@phosphor-icons/core/regular/pencil-simple.svg?raw";
import pencilSimpleSlash from "@phosphor-icons/core/regular/pencil-simple-slash.svg?raw";
import plug from "@phosphor-icons/core/regular/plug.svg?raw";
import plugs from "@phosphor-icons/core/regular/plugs.svg?raw";
import plus from "@phosphor-icons/core/regular/plus.svg?raw";
import plusMinus from "@phosphor-icons/core/regular/plus-minus.svg?raw";
import prohibit from "@phosphor-icons/core/regular/prohibit.svg?raw";
import pushPin from "@phosphor-icons/core/regular/push-pin.svg?raw";
import pushPinSlash from "@phosphor-icons/core/regular/push-pin-slash.svg?raw";
import question from "@phosphor-icons/core/regular/question.svg?raw";
import quotes from "@phosphor-icons/core/regular/quotes.svg?raw";
import radioButton from "@phosphor-icons/core/regular/radio-button.svg?raw";
import robot from "@phosphor-icons/core/regular/robot.svg?raw";
import sidebarSimple from "@phosphor-icons/core/regular/sidebar-simple.svg?raw";
import signIn from "@phosphor-icons/core/regular/sign-in.svg?raw";
import slidersHorizontal from "@phosphor-icons/core/regular/sliders-horizontal.svg?raw";
import sparkle from "@phosphor-icons/core/regular/sparkle.svg?raw";
import stack from "@phosphor-icons/core/regular/stack.svg?raw";
import stop from "@phosphor-icons/core/regular/stop.svg?raw";
import sun from "@phosphor-icons/core/regular/sun.svg?raw";
import terminal from "@phosphor-icons/core/regular/terminal.svg?raw";
import terminalWindow from "@phosphor-icons/core/regular/terminal-window.svg?raw";
import textAlignLeft from "@phosphor-icons/core/regular/text-align-left.svg?raw";
import trash from "@phosphor-icons/core/regular/trash.svg?raw";
import warning from "@phosphor-icons/core/regular/warning.svg?raw";
import warningCircle from "@phosphor-icons/core/regular/warning-circle.svg?raw";
import wifiSlash from "@phosphor-icons/core/regular/wifi-slash.svg?raw";
import wrench from "@phosphor-icons/core/regular/wrench.svg?raw";
import x from "@phosphor-icons/core/regular/x.svg?raw";
import stopFill from "@phosphor-icons/core/fill/stop-fill.svg?raw";

export type IconProps = Omit<ComponentProps<"svg">, "ref" | "children"> & { size?: number | string };
export type IconComponent = (props: IconProps) => JSX.Element;

// Same defaults as Lucide: 24 px unless a size class or prop overrides it, hidden from assistive
// technology unless labelled.
function phosphor(svg: string, mirrored?: "mirrored"): IconComponent {
  const body = svg.slice(svg.indexOf(">") + 1, svg.lastIndexOf("</svg>"));
  const markup = { __html: mirrored ? `<g transform="matrix(-1 0 0 1 256 0)">${body}</g>` : body };
  return function PhosphorIcon({ size = 24, ...props }) {
    const labelled = props["aria-label"] !== undefined || props["aria-labelledby"] !== undefined;
    return (
      <svg
        xmlns="http://www.w3.org/2000/svg"
        width={size}
        height={size}
        viewBox="0 0 256 256"
        fill="currentColor"
        aria-hidden={labelled ? undefined : true}
        {...props}
        dangerouslySetInnerHTML={markup}
      />
    );
  };
}

function lucide(Icon: LucideIcon): IconComponent {
  return function LucideFallbackIcon(props) {
    return <Icon strokeWidth={1.5} {...props} />;
  };
}

export const AlertTriangleIcon = phosphor(warning);
export const AlignLeftIcon = phosphor(textAlignLeft);
export const ArchiveIcon = phosphor(archive);
export const ArchiveRestoreIcon = phosphor(boxArrowUp);
export const ArrowDownIcon = phosphor(arrowDown);
export const ArrowDownToLineIcon = phosphor(arrowLineDown);
export const ArrowLeftIcon = phosphor(arrowLeft);
export const ArrowRightIcon = phosphor(arrowRight);
export const ArrowUpCircleIcon = phosphor(arrowCircleUp);
export const ArrowUpIcon = phosphor(arrowUp);
export const BanIcon = phosphor(prohibit);
export const BellIcon = phosphor(bell);
export const BotIcon = phosphor(robot);
export const BracesIcon = phosphor(bracketsCurly);
export const BrainIcon = phosphor(brain);
export const BroadcastIcon = phosphor(broadcast);
export const ChartPieIcon = phosphor(chartPieSlice);
export const CheckCheckIcon = phosphor(checks);
export const CheckIcon = phosphor(check);
export const ChevronDownIcon = phosphor(caretDown);
export const ChevronLeftIcon = phosphor(caretLeft);
export const ChevronRightIcon = phosphor(caretRight);
export const ChevronUpIcon = phosphor(caretUp);
export const CircleAlertIcon = phosphor(warningCircle);
export const CircleCheckIcon = phosphor(checkCircle);
export const CircleDashedIcon = phosphor(circleDashed);
export const CircleDotIcon = phosphor(radioButton);
export const CircleHelpIcon = phosphor(question);
export const ClockIcon = phosphor(clock);
export const CodeIcon = phosphor(code);
export const Columns2Icon = phosphor(columns);
export const CopyIcon = phosphor(copy);
export const CornerDownLeftIcon = phosphor(arrowElbowDownLeft);
export const CornerDownRightIcon = phosphor(arrowElbowDownRight);
export const CornerLeftUpIcon = phosphor(arrowElbowLeftUp);
export const DownloadIcon = phosphor(downloadSimple);
export const EllipsisIcon = phosphor(dotsThree);
export const ExternalLinkIcon = phosphor(arrowSquareOut);
export const EyeIcon = phosphor(eye);
export const EyeOffIcon = phosphor(eyeSlash);
export const FileCogIcon = lucide(FileCog);
export const FileDiffIcon = phosphor(plusMinus);
export const FileIcon = phosphor(file);
export const FileKeyIcon = phosphor(fileLock);
export const FilePenIcon = lucide(FilePen);
export const FileSearchIcon = phosphor(fileMagnifyingGlass);
export const FileTextIcon = phosphor(fileText);
export const FileUpIcon = phosphor(fileArrowUp);
export const FolderGit2Icon = lucide(FolderGit2);
export const FolderIcon = phosphor(folder);
export const FolderInputIcon = lucide(FolderInput);
export const FolderMinusIcon = phosphor(folderMinus);
export const FolderOpenIcon = phosphor(folderOpen);
export const FolderPlusIcon = phosphor(folderPlus);
export const FolderXIcon = phosphor(folderDashed);
export const GaugeIcon = phosphor(gauge);
export const GitBranchIcon = phosphor(gitBranch);
export const GitBranchPlusIcon = lucide(GitBranchPlus);
export const GitCommitHorizontalIcon = phosphor(gitCommit);
export const GitDiffIcon = phosphor(gitDiff);
export const GitForkIcon = phosphor(gitFork);
export const GlobeIcon = phosphor(globe);
export const HandIcon = phosphor(handPalm);
export const HardDriveIcon = phosphor(hardDrive);
export const HistoryIcon = phosphor(clockCounterClockwise);
export const ImageIcon = phosphor(image);
export const InfoIcon = phosphor(info);
export const KeyRoundIcon = phosphor(key);
export const LayersIcon = phosphor(stack);
export const LightbulbIcon = phosphor(lightbulb);
export const ListFilterIcon = phosphor(funnelSimple);
export const ListTodoIcon = phosphor(listChecks);
export const LoaderCircleIcon = phosphor(circleNotch);
export const LockIcon = phosphor(lockSimple);
export const LockOpenIcon = phosphor(lockSimpleOpen);
export const LogInIcon = phosphor(signIn);
export const MessageSquareIcon = phosphor(chatCircle);
export const MessageSquareTextIcon = phosphor(chatCenteredText);
export const MicIcon = phosphor(microphone);
export const MinusIcon = phosphor(minus);
export const MonitorIcon = phosphor(monitor);
export const MoonIcon = phosphor(moon);
export const MoreHorizontalIcon = phosphor(dotsThree);
export const PaintbrushIcon = phosphor(paintBrush);
export const PaletteIcon = phosphor(palette);
export const PanelLeftCloseIcon = phosphor(sidebarSimple);
export const PanelLeftIcon = phosphor(sidebarSimple);
export const PanelLeftOpenIcon = phosphor(sidebarSimple);
export const PanelRightCloseIcon = phosphor(sidebarSimple, "mirrored");
export const PanelRightOpenIcon = phosphor(sidebarSimple, "mirrored");
export const PaperclipIcon = phosphor(paperclip);
export const PencilIcon = phosphor(pencilSimple);
export const PencilOffIcon = phosphor(pencilSimpleSlash);
export const PlayIcon = phosphor(play);
export const PinIcon = phosphor(pushPin);
export const PinOffIcon = phosphor(pushPinSlash);
export const PlugIcon = phosphor(plug);
export const PlusIcon = phosphor(plus);
export const QuoteIcon = phosphor(quotes);
export const RectangleEllipsisIcon = phosphor(password);
export const RefreshCwIcon = phosphor(arrowClockwise);
export const ReplyIcon = phosphor(arrowBendUpLeft);
export const RotateCcwIcon = phosphor(arrowCounterClockwise);
export const SearchIcon = phosphor(magnifyingGlass);
export const ServerIcon = phosphor(hardDrives);
export const SettingsIcon = phosphor(gear);
export const SlashIcon = lucide(Slash);
export const SlidersHorizontalIcon = phosphor(slidersHorizontal);
export const SmartphoneIcon = phosphor(deviceMobile);
export const SparklesIcon = phosphor(sparkle);
export const SquareArrowOutUpRightIcon = phosphor(arrowSquareOut);
export const SquareFillIcon = phosphor(stopFill);
export const SquareIcon = phosphor(stop);
export const SquarePenIcon = phosphor(notePencil);
export const SquareTerminalIcon = phosphor(terminalWindow);
export const SunIcon = phosphor(sun);
export const TerminalIcon = phosphor(terminal);
export const Trash2Icon = phosphor(trash);
export const TreeStructureIcon = phosphor(treeStructure);
export const TriangleAlertIcon = phosphor(warning);
export const Undo2Icon = phosphor(arrowUUpLeft);
export const UnplugIcon = phosphor(plugs);
export const WifiOffIcon = phosphor(wifiSlash);
export const WrenchIcon = phosphor(wrench);
export const XIcon = phosphor(x);
export const ZapIcon = phosphor(lightning);
export const ZoomInIcon = phosphor(magnifyingGlassPlus);
export const ZoomOutIcon = phosphor(magnifyingGlassMinus);
