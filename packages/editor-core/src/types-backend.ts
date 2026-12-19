/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The backend contract, segregated per domain. A surface
 * depends on the facet it uses; the full Backend is the
 * composition both implementations provide. The preview
 * implements the document, workspace, and settings facets
 * for real and reports the desktop-only facets as such. */

import type {
  DirectoryListing,
  DocumentSummary,
  EncodingMode,
  FilteredLine,
  FindResult,
  FolderSearchOptions,
  FolderSearchResult,
  ImageData,
  ImportResult,
  ReplaceResult,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
  TailPollResult,
} from "./types-document";
import type {
  LspApplySummary,
  LspCodeAction,
  LspCommand,
  LspCompletion,
  LspDiagnostic,
  LspHover,
  LspLocation,
  LspPrepareRename,
  LspSignatureHelp,
  LspStatus,
  LspWorkspaceEdit,
} from "./types-lsp";
import type {
  GitBranches,
  GitCommitResult,
  GitCredentials,
  GitDiff,
  GitRemote,
  GitStashEntry,
  GitStatus,
  GitTransfer,
} from "./types-git";
import type {
  DbPage,
  DbParam,
  DbSchema,
  DbSummary,
  DbWriteOutcome,
  PgConfigInput,
} from "./types-database";
import type {
  AgentApplied,
  AgentProposal,
  AgentProposalInput,
  MergeResolution,
  MergeSession,
  ReviewList,
} from "./types-review";
import type {
  ImageEditOperation,
  ImageEditResult,
  ImageEditSaved,
  PluginCallResult,
  PluginManifestInfo,
  PluginSummary,
  PluginTextResult,
  PluginValue,
} from "./types-plugin";

export interface DocumentBackend {
  /** Open documents in tab order, kept current by every call. */
  docs: DocumentSummary[];
  /** Open a path, or activate the document already bound to it. */
  open(path: string): Promise<Stats>;
  /** Create a new untitled document. */
  newDocument(): Promise<Stats>;
  /** Statistics for an already open document (tab switch). */
  activate(id: number): Promise<Stats>;
  /** Refresh and return every open document in tab order. */
  listDocuments(): Promise<DocumentSummary[]>;
  /** Close a document. With discard, unsaved edits are dropped
   * for good (the journal is checkpointed); without it, a dirty
   * document's journal stays and reopening recovers the edits. */
  close(id: number, discard: boolean): Promise<DocumentSummary[]>;
  getLines(id: number, start: number, count: number): Promise<string[]>;
  /** Image data for an image document. Throws for text
   * documents and for images past the size cap. */
  imageData(id: number): Promise<ImageData>;
  insert(id: number, line: number, column: number, text: string): Promise<Stats>;
  deleteRange(
    id: number,
    startLine: number,
    startColumn: number,
    endLine: number,
    endColumn: number,
  ): Promise<Stats>;
  undo(id: number): Promise<Stats>;
  redo(id: number): Promise<Stats>;
  save(id: number): Promise<Stats>;
  /** Save under a new path and bind the document to it. Refused
   * when another open document already owns the target. */
  saveAs(id: number, path: string): Promise<Stats>;
  find(id: number, query: string): Promise<FindResult>;
  /** Literal search across a folder tree, respecting ignore
   * files. Dirty open documents under the root are searched
   * from memory, so unsaved edits are what results describe.
   * The desktop walks and matches in Rust; the preview
   * searches its virtual tree. */
  searchFolder(
    root: string,
    query: string,
    options: FolderSearchOptions,
  ): Promise<FolderSearchResult>;
  /** Cache a line filter backend-side; null clears it. Returns
   * the matching-line count. The index never crosses IPC whole:
   * rows are fetched with getFilteredLines. */
  setFilter(id: number, query: string | null): Promise<{ total: number }>;
  getFilteredLines(
    id: number,
    startRow: number,
    count: number,
  ): Promise<FilteredLine[]>;
  /** Filter row of an original line, or null when filtered out. */
  rowOfLine(id: number, line: number): Promise<number | null>;
  /** Fold externally appended bytes into the document. */
  pollTail(id: number): Promise<TailPollResult>;
  setEncoding(id: number, encoding: string, mode: EncodingMode): Promise<Stats>;
  setLineEnding(id: number, lineEnding: string): Promise<Stats>;
  replaceAll(id: number, query: string, replacement: string): Promise<ReplaceResult>;
  /** Reorder open documents (tab drag) to the given id order. */
  reorderDocuments(ids: number[]): Promise<DocumentSummary[]>;
  /** Import browser-dropped files and directories. With a
   * directory, they land in that tree folder; without one, a
   * single dropped folder becomes the workspace and loose
   * files open as documents. Desktop drops arrive as paths
   * instead and never call this. */
  importFiles(
    directory: string | null,
    files: { path: string; file: File }[],
    directories?: string[],
  ): Promise<ImportResult>;
}

export interface WorkspaceBackend {
  /** Native open-file dialog, then open the chosen file. Null
   * when the user cancels. The preview reads the picked file
   * into a new in-memory document instead. */
  pickOpenFile(): Promise<Stats | null>;
  /** Native save-file dialog. Null when the user cancels, and
   * always null in the preview, which has no filesystem: the UI
   * asks for a name itself there. */
  pickSaveFile(defaultName: string): Promise<string | null>;
  /** The workspace directory opened at startup, if any. Both
   * backends start with none until the user opens a directory. */
  workspace(): Promise<DirectoryListing | null>;
  /** Native open-directory dialog, then list the chosen
   * directory. Null when the user cancels. The preview reads
   * the picked directory into a virtual tree instead. */
  pickOpenDirectory(): Promise<DirectoryListing | null>;
  /** List one directory level for tree expansion. */
  listDirectory(path: string): Promise<DirectoryListing>;
  /** Create a file or folder under a directory. The name may
   * contain path segments, creating intermediate folders, as
   * in VS Code. Returns the created path; refuses to overwrite. */
  createEntry(
    parent: string,
    name: string,
    isDirectory: boolean,
  ): Promise<string>;
  /** Rename one entry in place. Open documents under it follow. */
  renameEntry(path: string, newName: string): Promise<string>;
  /** Move or copy one entry into a directory. A copy whose
   * name is taken is uniquified ("name copy"); a move onto an
   * existing name is refused. Open documents follow a move. */
  transferEntry(
    path: string,
    destinationDirectory: string,
    copy: boolean,
  ): Promise<string>;
  /** Delete entries: the desktop moves them to the system
   * trash, the preview removes them from its virtual tree.
   * Open documents under them are closed. */
  deleteEntries(paths: string[]): Promise<void>;
  /** Reveal an entry in the system file manager. The preview
   * has no file manager and reports that honestly. */
  revealEntry(path: string): Promise<void>;
  /** Native open-file dialog returning just the path, for
   * panels that name files. Null when cancelled; always
   * null in the preview. */
  pickFilePath(): Promise<string | null>;
  /** Native open-directory dialog returning just the path. */
  pickDirectoryPath(): Promise<string | null>;
}

export interface SettingsBackend {
  /** Both settings documents. The hint is an open document path,
   * used to find the workspace root; nothing is created. */
  loadSettings(workspaceHint?: string): Promise<SettingsFiles>;
  /** Atomically replaces one settings document, creating
   * directories. Refused when that document is open in the
   * editor, where edits go through the journal instead. */
  writeSettings(
    scope: SettingsScope,
    text: string,
    workspaceHint?: string,
  ): Promise<SettingsFile>;
  /** Creates the settings template when missing; returns the
   * current document either way. */
  ensureSettings(
    scope: SettingsScope,
    workspaceHint?: string,
  ): Promise<SettingsFile>;
}

export interface LspBackend {
  /** Language-server state for a document. The preview has no
   * subprocesses and reports `unsupported` honestly. */
  lspStatus(id: number): Promise<LspStatus>;
  lspDiagnostics(id: number): Promise<LspDiagnostic[]>;
  lspCompletion(
    id: number,
    line: number,
    column: number,
  ): Promise<LspCompletion[]>;
  lspHover(id: number, line: number, column: number): Promise<LspHover | null>;
  lspDefinition(
    id: number,
    line: number,
    column: number,
  ): Promise<LspLocation[]>;
  lspPrepareRename(
    id: number,
    line: number,
    column: number,
  ): Promise<LspPrepareRename | null>;
  /** The workspace edit for a rename; apply it explicitly
   * with `lspApplyEdit`. */
  lspRename(
    id: number,
    line: number,
    column: number,
    newName: string,
  ): Promise<LspWorkspaceEdit>;
  lspReferences(
    id: number,
    line: number,
    column: number,
  ): Promise<LspLocation[]>;
  lspCodeActions(
    id: number,
    startLine: number,
    startColumn: number,
    endLine: number,
    endColumn: number,
  ): Promise<LspCodeAction[]>;
  lspResolveCodeAction(
    id: number,
    action: LspCodeAction,
  ): Promise<LspCodeAction>;
  /** Executes a code-action command; edits the server sends
   * back are applied and summarized. `workspaceRoot`
   * contains every applied edit: targets outside it that
   * are not open documents are refused. */
  lspExecuteCommand(
    id: number,
    command: LspCommand,
    workspaceRoot: string | null,
  ): Promise<LspApplySummary>;
  lspApplyEdit(
    edit: LspWorkspaceEdit,
    workspaceRoot: string | null,
  ): Promise<LspApplySummary>;
  lspSignatureHelp(
    id: number,
    line: number,
    column: number,
  ): Promise<LspSignatureHelp | null>;
}

export interface GitBackend {
  /** Git status of the repository containing the workspace
   * folder. The preview has no filesystem and reports
   * `unavailable` honestly. */
  gitStatus(root: string): Promise<GitStatus>;
  /** Bounded diff of one repository-relative path. */
  gitDiff(root: string, path: string, staged: boolean): Promise<GitDiff>;
  /** Stage exactly the named paths; nothing implicit. */
  gitStage(root: string, paths: string[]): Promise<void>;
  /** Unstage exactly the named paths. */
  gitUnstage(root: string, paths: string[]): Promise<void>;
  /** Commit exactly what is staged, with this message. */
  gitCommit(root: string, message: string): Promise<GitCommitResult>;
  gitBranches(root: string): Promise<GitBranches>;
  /** Create a branch at HEAD; checkout only when asked. */
  gitCreateBranch(
    root: string,
    name: string,
    checkout: boolean,
  ): Promise<void>;
  /** Switch branches; refused when it would overwrite
   * uncommitted changes. Nothing is stashed implicitly. */
  gitSwitchBranch(root: string, name: string): Promise<void>;
  gitDeleteBranch(
    root: string,
    name: string,
    forceUnmerged: boolean,
  ): Promise<void>;
  gitStashList(root: string): Promise<GitStashEntry[]>;
  gitStashPush(
    root: string,
    message: string,
    includeUntracked: boolean,
    keepIndex: boolean,
  ): Promise<string>;
  gitStashPop(root: string, index: number, id: string): Promise<void>;
  gitStashDrop(root: string, index: number, id: string): Promise<void>;
  gitRemotes(root: string): Promise<GitRemote[]>;
  /** Fetch one named remote with per-action credentials. */
  gitFetch(
    root: string,
    remote: string,
    prune: boolean,
    credentials: GitCredentials,
  ): Promise<GitTransfer>;
  /** Push one branch to one named remote; never forced. */
  gitPush(
    root: string,
    remote: string,
    branch: string | null,
    setUpstream: boolean,
    credentials: GitCredentials,
  ): Promise<GitTransfer>;
}

export interface DatabaseBackend {
  /** Native open-file dialog, then open the chosen SQLite
   * database read-only. Null when the user cancels. The
   * preview has no filesystem and reports the panel as a
   * desktop capability instead of faking a database. */
  dbPickOpen(writable: boolean): Promise<DbSummary | null>;
  /** Open a SQLite database read-only; the file is never
   * modified in this mode. */
  dbOpen(path: string): Promise<DbSummary>;
  /** Open a SQLite database writable, explicitly. The file
   * must already exist. */
  dbOpenWritable(path: string): Promise<DbSummary>;
  /** Connect to PostgreSQL with explicit config. */
  dbConnectPostgres(config: PgConfigInput): Promise<DbSummary>;
  /** Execute one write statement in a writable session. */
  dbExecute(
    id: number,
    sql: string,
    params: DbParam[],
  ): Promise<DbWriteOutcome>;
  dbBegin(id: number): Promise<DbSummary>;
  dbCommit(id: number): Promise<DbSummary>;
  dbRollback(id: number): Promise<DbSummary>;
  dbClose(id: number): Promise<void>;
  /** Fresh schema listing for an open session. */
  dbSchema(id: number): Promise<DbSchema>;
  /** One page of a table or view. */
  dbTablePage(
    id: number,
    table: string,
    offset: number,
    limit: number,
  ): Promise<DbPage>;
  /** One page of a single read-only statement, with bound
   * parameters. Writes are rejected backend-side. */
  dbQuery(
    id: number,
    sql: string,
    params: DbParam[],
    offset: number,
    limit: number,
  ): Promise<DbPage>;
}

export interface ReviewBackend {
  /** Start a merge review: the open document is ours, the
   * named files are base and theirs. */
  mergeStart(
    documentId: number,
    basePath: string,
    theirsPath: string,
    unit: "line" | "block",
  ): Promise<MergeSession>;
  /** Apply one resolution per conflict, in order, through a
   * verified transaction. */
  mergeApply(
    sessionId: number,
    resolutions: MergeResolution[],
  ): Promise<{ stats: Stats; changed: boolean }>;
  mergeDiscard(sessionId: number): Promise<void>;
  /** Store an agent proposal for review; applies nothing. */
  agentPropose(input: AgentProposalInput): Promise<AgentProposal>;
  /** Approve and apply a proposal, revalidated backend-side. */
  agentApply(
    proposalId: number,
  ): Promise<{ stats: Stats; applied: AgentApplied }>;
  agentDiscard(proposalId: number): Promise<void>;
  agentRollback(
    appliedId: number,
  ): Promise<{ stats: Stats; applied: AgentApplied }>;
  /** Give up an applied record's rollback. */
  agentDiscardApplied(appliedId: number): Promise<void>;
  reviewList(): Promise<ReviewList>;
}

export interface PluginBackend {
  /** Read a plugin manifest without loading the plugin. */
  pluginInspect(directory: string): Promise<PluginManifestInfo>;
  /** Install and load a plugin with explicit grants. */
  pluginInstall(
    directory: string,
    granted: string[],
  ): Promise<PluginSummary>;
  pluginList(): Promise<PluginSummary[]>;
  pluginEnable(id: number): Promise<PluginSummary>;
  pluginDisable(id: number): Promise<PluginSummary>;
  pluginUninstall(id: number): Promise<void>;
  pluginCall(
    id: number,
    fn: string,
    args: PluginValue[],
  ): Promise<PluginCallResult>;
  pluginCallText(
    id: number,
    fn: string,
    text: string,
  ): Promise<PluginTextResult>;
  /** Apply a pixel operation to an image document through
   * an installed plugin. Returns a preview; the file on
   * disk is not touched. */
  imageApplyPlugin(
    documentId: number,
    pluginId: number,
    operation: ImageEditOperation,
    amount: number,
  ): Promise<ImageEditResult>;
  /** Write the pending edited copy to a new PNG file.
   * Refused for an existing file or a non-PNG name. */
  imageSaveEdit(documentId: number, path: string): Promise<ImageEditSaved>;
  /** Drop the pending edited preview. */
  imageDiscardEdit(documentId: number): Promise<void>;
}

/** The facets the browser preview implements for real. */
export interface PreviewBackend
  extends DocumentBackend, WorkspaceBackend, SettingsBackend {
  kind: "memory";
}

/** The full contract both backends provide. */
export interface Backend
  extends
    DocumentBackend,
    WorkspaceBackend,
    SettingsBackend,
    LspBackend,
    GitBackend,
    DatabaseBackend,
    ReviewBackend,
    PluginBackend {
  kind: "tauri" | "memory";
}
