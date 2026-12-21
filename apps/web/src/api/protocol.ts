import type { AgentMentionsParams } from "./bindings/AgentMentionsParams";
import type { AgentMentionsResult } from "./bindings/AgentMentionsResult";
import type { AgentOptionsParams } from "./bindings/AgentOptionsParams";
import type { AgentOptionsResult } from "./bindings/AgentOptionsResult";
import type { AgentsResult } from "./bindings/AgentsResult";
import type { AppInfo } from "./bindings/AppInfo";
import type { AuthenticateParams } from "./bindings/AuthenticateParams";
import type { AuthenticateResult } from "./bindings/AuthenticateResult";
import type { BadgeParams } from "./bindings/BadgeParams";
import type { Empty } from "./bindings/Empty";
import type { FsFindParams } from "./bindings/FsFindParams";
import type { FsEntry } from "./bindings/FsEntry";
import type { FsFindResult } from "./bindings/FsFindResult";
import type { FsListParams } from "./bindings/FsListParams";
import type { FsListResult } from "./bindings/FsListResult";
import type { GitBlameParams } from "./bindings/GitBlameParams";
import type { GitBlameResult } from "./bindings/GitBlameResult";
import type { GitCommitDiffParams } from "./bindings/GitCommitDiffParams";
import type { GitCommitDiffResult } from "./bindings/GitCommitDiffResult";
import type { GitCommitParams } from "./bindings/GitCommitParams";
import type { GitCommitResult } from "./bindings/GitCommitResult";
import type { GitDiffParams } from "./bindings/GitDiffParams";
import type { GitLogParams } from "./bindings/GitLogParams";
import type { GitLogResult } from "./bindings/GitLogResult";
import type { GitDiffResult } from "./bindings/GitDiffResult";
import type { GitReviewParams } from "./bindings/GitReviewParams";
import type { GitReviewContextParams } from "./bindings/GitReviewContextParams";
import type { GitReviewRow } from "./bindings/GitReviewRow";
import type { GitReviewResult } from "./bindings/GitReviewResult";
import type { GitBranchesResult } from "./bindings/GitBranchesResult";
import type { GitStatusResult } from "./bindings/GitStatusResult";
import type { HelloParams } from "./bindings/HelloParams";
import type { NotifyParams } from "./bindings/NotifyParams";
import type { OpenExternalParams } from "./bindings/OpenExternalParams";
import type { OptionsResult } from "./bindings/OptionsResult";
import type { Pairing } from "./bindings/Pairing";
import type { Prefs } from "./bindings/Prefs";
import type { PresenceParams } from "./bindings/PresenceParams";
import type { Project } from "./bindings/Project";
import type { ProjectAddParams } from "./bindings/ProjectAddParams";
import type { ProjectArchiveResult } from "./bindings/ProjectArchiveResult";
import type { ProjectUpdateParams } from "./bindings/ProjectUpdateParams";
import type { ProjectsResult } from "./bindings/ProjectsResult";
import type { RemoteRevokeParams } from "./bindings/RemoteRevokeParams";
import type { RemoteSetParams } from "./bindings/RemoteSetParams";
import type { RemoteStatus } from "./bindings/RemoteStatus";
import type { ReviewNote } from "./bindings/ReviewNote";
import type { ReviewSaveParams } from "./bindings/ReviewSaveParams";
import type { RewindFilesResult } from "./bindings/RewindFilesResult";
import type { SearchParams } from "./bindings/SearchParams";
import type { SearchResult } from "./bindings/SearchResult";
import type { ServerEvent } from "./bindings/ServerEvent";
import type { WorkflowArchiveParams } from "./bindings/WorkflowArchiveParams";
import type { WorkflowDecideParams } from "./bindings/WorkflowDecideParams";
import type { WorkflowRunIdParams } from "./bindings/WorkflowRunIdParams";
import type { WorkflowRunResult } from "./bindings/WorkflowRunResult";
import type { WorkflowRunsParams } from "./bindings/WorkflowRunsParams";
import type { WorkflowRunsResult } from "./bindings/WorkflowRunsResult";
import type { WorkflowSetLimitParams } from "./bindings/WorkflowSetLimitParams";
import type { WorkflowStartParams } from "./bindings/WorkflowStartParams";
import type { WorkflowStepParams } from "./bindings/WorkflowStepParams";
import type { WorkflowTemplateIdParams } from "./bindings/WorkflowTemplateIdParams";
import type { WorkflowTemplateParams } from "./bindings/WorkflowTemplateParams";
import type { WorkflowTemplatesResult } from "./bindings/WorkflowTemplatesResult";
import type { Settings } from "./bindings/Settings";
import type { SettingsUpdateParams } from "./bindings/SettingsUpdateParams";
import type { ThreadAcknowledgeFailureParams } from "./bindings/ThreadAcknowledgeFailureParams";
import type { ThreadForkParams } from "./bindings/ThreadForkParams";
import type { ThreadDetachParams } from "./bindings/ThreadDetachParams";
import type { ThreadIdParams } from "./bindings/ThreadIdParams";
import type { ThreadFindParams } from "./bindings/ThreadFindParams";
import type { ThreadFindResult } from "./bindings/ThreadFindResult";
import type { ThreadItemsParams } from "./bindings/ThreadItemsParams";
import type { ThreadItemsResult } from "./bindings/ThreadItemsResult";
import type { ThreadOpenParams } from "./bindings/ThreadOpenParams";
import type { ThreadOpenResult } from "./bindings/ThreadOpenResult";
import type { ThreadQueueCancelParams } from "./bindings/ThreadQueueCancelParams";
import type { ThreadSteerQueuedParams } from "./bindings/ThreadSteerQueuedParams";
import type { ThreadRawParams } from "./bindings/ThreadRawParams";
import type { ThreadRawResult } from "./bindings/ThreadRawResult";
import type { ThreadRespondParams } from "./bindings/ThreadRespondParams";
import type { ThreadResult } from "./bindings/ThreadResult";
import type { ThreadRewindFilesParams } from "./bindings/ThreadRewindFilesParams";
import type { ThreadRollbackParams } from "./bindings/ThreadRollbackParams";
import type { ThreadSideQuestionParams } from "./bindings/ThreadSideQuestionParams";
import type { ThreadSideQuestionResult } from "./bindings/ThreadSideQuestionResult";
import type { ThreadSendParams } from "./bindings/ThreadSendParams";
import type { ThreadSetOptionParams } from "./bindings/ThreadSetOptionParams";
import type { ThreadStartParams } from "./bindings/ThreadStartParams";
import type { ThreadUpdateParams } from "./bindings/ThreadUpdateParams";
import type { ThreadSetDeletedParams } from "./bindings/ThreadSetDeletedParams";
import type { ThreadsListParams } from "./bindings/ThreadsListParams";
import type { ThreadsListResult } from "./bindings/ThreadsListResult";
import type { UpdateCheckResult } from "./bindings/UpdateCheckResult";
import type { UpdateInstallParams } from "./bindings/UpdateInstallParams";
import type { UpdateInstallResult } from "./bindings/UpdateInstallResult";
import type { VoiceModelParams } from "./bindings/VoiceModelParams";
import type { VoiceCleanupParams } from "./bindings/VoiceCleanupParams";
import type { VoiceCleanupResult } from "./bindings/VoiceCleanupResult";
import type { VoiceStatus } from "./bindings/VoiceStatus";
import type { VoiceTranscribeParams } from "./bindings/VoiceTranscribeParams";
import type { VoiceTranscribeResult } from "./bindings/VoiceTranscribeResult";
import type { WorkspaceAssetParams } from "./bindings/WorkspaceAssetParams";
import type { WorkspaceDownloadParams } from "./bindings/WorkspaceDownloadParams";
import type { WorkspaceDownloadResult } from "./bindings/WorkspaceDownloadResult";
import type { WorkspaceAssetResult } from "./bindings/WorkspaceAssetResult";
import type { WorkspaceFileParams } from "./bindings/WorkspaceFileParams";
import type { WorkspaceFileResult } from "./bindings/WorkspaceFileResult";
import type { FilePreviewContent } from "./bindings/FilePreviewContent";
import type { WorkspacePathParams } from "./bindings/WorkspacePathParams";
import type { WorktreesResult } from "./bindings/WorktreesResult";
import type { CreateWorktreeParams } from "./bindings/CreateWorktreeParams";
import type { CreateWorktreeResult } from "./bindings/CreateWorktreeResult";

export const PROTOCOL_VERSION = 1;
export const MAX_SEND_BACK_LIMIT = 100;

export interface Methods {
  "app.hello": [HelloParams, AppInfo];
  "app.ping": [Empty, Empty];
  "agents.list": [Empty, AgentsResult];
  "agents.refresh": [Empty, AgentsResult];
  "agents.authenticate": [AuthenticateParams, AuthenticateResult];
  "agents.warmCodex": [Empty, Empty];
  "agents.options": [AgentOptionsParams, AgentOptionsResult];
  "agents.mentions": [AgentMentionsParams, AgentMentionsResult];
  "projects.list": [Empty, ProjectsResult];
  "projects.add": [ProjectAddParams, Project];
  "projects.remove": [ProjectAddParams, Empty];
  "projects.archiveThreads": [ProjectAddParams, ProjectArchiveResult];
  "projects.update": [ProjectUpdateParams, Project];
  "threads.list": [ThreadsListParams, ThreadsListResult];
  "threads.active": [Empty, ThreadsListResult];
  "threads.open": [ThreadOpenParams, ThreadOpenResult];
  "threads.close": [ThreadIdParams, Empty];
  "threads.items": [ThreadItemsParams, ThreadItemsResult];
  "threads.find": [ThreadFindParams, ThreadFindResult];
  "threads.start": [ThreadStartParams, ThreadResult];
  "threads.send": [ThreadSendParams, Empty];
  "threads.cancelQueued": [ThreadQueueCancelParams, Empty];
  "threads.editQueued": [ThreadQueueCancelParams, Empty];
  "threads.steerQueued": [ThreadSteerQueuedParams, Empty];
  "threads.fork": [ThreadForkParams, ThreadResult];
  "threads.interrupt": [ThreadIdParams, Empty];
  "threads.setOption": [ThreadSetOptionParams, OptionsResult];
  "threads.respond": [ThreadRespondParams, Empty];
  "threads.update": [ThreadUpdateParams, ThreadResult];
  "threads.setDeleted": [ThreadSetDeletedParams, Empty];
  "threads.acknowledgeFailure": [ThreadAcknowledgeFailureParams, ThreadResult];
  "threads.detach": [ThreadDetachParams, Empty];
  "threads.raw": [ThreadRawParams, ThreadRawResult];
  "threads.rollback": [ThreadRollbackParams, ThreadOpenResult];
  "threads.rewindFiles": [ThreadRewindFilesParams, RewindFilesResult];
  "threads.sideQuestion": [ThreadSideQuestionParams, ThreadSideQuestionResult];
  "search.threads": [SearchParams, SearchResult];
  "fs.list": [FsListParams, FsListResult];
  "fs.find": [FsFindParams, FsFindResult];
  "workspace.gitStatus": [WorkspacePathParams, GitStatusResult];
  "workspace.gitDiff": [GitDiffParams, GitDiffResult];
  "workspace.gitReview": [GitReviewParams, GitReviewResult];
  "workspace.gitLog": [GitLogParams, GitLogResult];
  "workspace.gitCommit": [GitCommitParams, GitCommitResult];
  "workspace.gitCommitDiff": [GitCommitDiffParams, GitCommitDiffResult];
  "workspace.gitBlame": [GitBlameParams, GitBlameResult];
  "workspace.gitReviewContext": [GitReviewContextParams, GitReviewRow[]];
  "workspace.listFiles": [WorkspaceFileParams, FsEntry[]];
  "workspace.saveReview": [ReviewSaveParams, ReviewNote];
  "workspace.readFile": [WorkspaceFileParams, WorkspaceFileResult];
  "workspace.readAsset": [WorkspaceAssetParams, WorkspaceAssetResult];
  "workspace.downloadFile": [WorkspaceDownloadParams, WorkspaceDownloadResult];
  "workspace.inlineImage": [WorkspaceFileParams, FilePreviewContent];
  "workspace.worktrees": [WorkspacePathParams, WorktreesResult];
  "workspace.gitBranches": [WorkspacePathParams, GitBranchesResult];
  "workspace.createWorktree": [CreateWorktreeParams, CreateWorktreeResult];
  "workspace.openExternal": [OpenExternalParams, Empty];
  "workflows.templates": [Empty, WorkflowTemplatesResult];
  "workflows.saveTemplate": [WorkflowTemplateParams, WorkflowTemplateParams];
  "workflows.deleteTemplate": [WorkflowTemplateIdParams, Empty];
  "workflows.start": [WorkflowStartParams, WorkflowRunResult];
  "workflows.list": [WorkflowRunsParams, WorkflowRunsResult];
  "workflows.get": [WorkflowRunIdParams, WorkflowRunResult];
  "workflows.decide": [WorkflowDecideParams, WorkflowRunResult];
  "workflows.setLimit": [WorkflowSetLimitParams, WorkflowRunResult];
  "workflows.resume": [WorkflowStepParams, WorkflowRunResult];
  "workflows.stopStep": [WorkflowStepParams, WorkflowRunResult];
  "workflows.stop": [WorkflowRunIdParams, WorkflowRunResult];
  "workflows.archive": [WorkflowArchiveParams, WorkflowRunResult];
  "app.notify": [NotifyParams, Empty];
  "app.setBadge": [BadgeParams, Empty];
  "app.presence": [PresenceParams, Empty];
  "app.checkUpdate": [Empty, UpdateCheckResult];
  "app.installUpdate": [UpdateInstallParams, UpdateInstallResult];
  "settings.get": [Empty, Settings];
  "settings.update": [SettingsUpdateParams, Settings];
  "prefs.get": [Empty, Prefs];
  "prefs.set": [Prefs, Empty];
  "remote.status": [Empty, RemoteStatus];
  "remote.set": [RemoteSetParams, RemoteStatus];
  "remote.createPairing": [Empty, Pairing];
  "remote.revokeDevice": [RemoteRevokeParams, RemoteStatus];
  "voice.status": [Empty, VoiceStatus];
  "voice.install": [VoiceModelParams, VoiceStatus];
  "voice.uninstall": [VoiceModelParams, VoiceStatus];
  "voice.transcribe": [VoiceTranscribeParams, VoiceTranscribeResult];
  "voice.cleanup": [VoiceCleanupParams, VoiceCleanupResult];
  "voice.warmup": [Empty, Empty];
}

export type Method = keyof Methods;
export type Params<M extends Method> = Methods[M][0];
export type Result<M extends Method> = Methods[M][1];

export type ConnectionStatus = "connecting" | "open" | "closed";

export type StatusListener = (
  status: ConnectionStatus,
  detail: { info: AppInfo | null; reconnected: boolean },
) => void;

export class RpcFailure extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

/** One connection to a Arco core, real or mocked. */
export interface Transport {
  request<M extends Method>(method: M, params: Params<M>): Promise<Result<M>>;
  onEvent(listener: (event: ServerEvent) => void): () => void;
  onStatus(listener: StatusListener): () => void;
  status(): ConnectionStatus;
  start(): void;
}

export interface AuthApi {
  session(): Promise<{ authenticated: boolean; remoteClient: boolean } | null>;
  local(token: string): Promise<{ ok: boolean; remoteClient?: boolean }>;
  pair(code: string, deviceName: string, proposedSession: string, remember: boolean): Promise<{ ok: boolean; message?: string; status?: number }>;
}
