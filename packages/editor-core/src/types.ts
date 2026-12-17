/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The backend contract shared by the Tauri core and the in-memory
 * preview. Documents are addressed by a stable numeric id in both:
 * under Tauri the Rust core owns every open document, its piece
 * table, journal, and undo history, and the UI renders a
 * virtualized window of lines fetched per frame; the preview keeps
 * the same documents in memory. Stats field names are snake_case
 * because that is the shape the Rust commands return; the memory
 * backend mirrors the shape. Durability differs and is reported,
 * never hidden: journaled, exists, and recovery fields say what
 * each backend can actually promise. */

/** Text documents are editable; image documents are read-only
 * views of a raster file and carry no lines, encoding, or undo. */
export type DocumentKind = "text" | "image";

export interface Stats {
  id: number;
  kind: DocumentKind;
  /** MIME type for image documents, null for text. */
  image_mime: string | null;
  name: string;
  /** Null while the document is untitled. */
  path: string | null;
  /** UTF-8 bytes of the decoded text; for an image, the file
   * size in bytes. */
  bytes: number;
  /** At least 1 for text: an empty document is one empty line,
   * and a trailing newline adds a final empty line. Both
   * backends report the same count for the same text. Zero
   * for an image document. */
  lines: number;
  dirty: boolean;
  /** Unsaved edits are in the journal (desktop only). */
  journaled: boolean;
  recovered_transactions: number;
  torn_tail: boolean;
  /** Journal belonged to different content and was discarded. */
  recovery_conflict: boolean;
  /** The bound path exists on disk (always true for a picked
   * preview file, false while untitled or not yet created). */
  exists: boolean;
  /** Undo steps available; zero means undo is unavailable. */
  undo_depth: number;
  /** Redo steps available; zero means redo is unavailable. */
  redo_depth: number;
  encoding: string;
  /** Basis of the encoding decision; a guess says so. */
  detection: string;
  decode_errors: boolean;
  line_ending: string;
}

export interface Match {
  line: number;
  column: number;
  /** Document byte offset in the decoded UTF-8 text. */
  offset: number;
}

/** Capped matches plus the true total. */
export interface FindResult {
  matches: Match[];
  total: number;
}

/** Alias that reads better next to the DOM lib's own names. */
export type FindMatch = Match;

/** One filtered row: original line number plus its text. */
export interface FilteredLine {
  line: number;
  text: string;
}

/** Tail-follow poll outcome. `changed` means the file was not a
 * clean append (or the backend has no file to follow). */
export interface TailPollResult {
  outcome: "unchanged" | "appended" | "changed";
  stats: Stats;
  appendedLines: number;
  /** Matching-line count when a filter is active, else null. */
  filterTotal: number | null;
}

export interface ReplaceResult {
  stats: Stats;
  replaced: number;
}

/** A document seeded into the preview backend, for tests. */
export interface SeedDoc {
  name: string;
  path: string;
  text: string;
  /** Raw file bytes; when present they are opened as a picked
   * file would be, so an image seed stays an image. */
  bytes?: Uint8Array;
}

/** What the tab strip and file panel need to know about a document. */
export interface DocumentSummary {
  id: number;
  kind: DocumentKind;
  name: string;
  path: string | null;
  dirty: boolean;
}

export type EncodingMode = "reopen" | "convert";

/** Image bytes for the viewer, as a data URL the webview can
 * render without network or filesystem access, plus the deep
 * header inspection (format, ICC, EXIF, structure) parsed
 * from those same bytes. */
export interface ImageData {
  mime: string;
  dataUrl: string;
  bytes: number;
  info: import("./image-info").ImageInfo;
}

/** Settings scope: user (~/.palim) or workspace (<root>/.palim). */
export type SettingsScope = "user" | "workspace";

/** One settings document as loaded. Missing files load empty. */
export interface SettingsFile {
  scope: SettingsScope;
  path: string;
  text: string;
  exists: boolean;
  /** Text includes journaled edits not yet saved. */
  recovered: boolean;
}

export interface SettingsFiles {
  user: SettingsFile;
  workspace: SettingsFile;
}

export type LineEnding = "LF" | "CRLF";

/** One entry in a directory listing. Directories expand lazily:
 * listing a directory never walks its children. */
export interface DirectoryEntry {
  name: string;
  path: string;
  isDirectory: boolean;
  isSymlink: boolean;
}

/** One directory level, directories first, then name order.
 * `truncated` is true when the level held more entries than the
 * listing cap; the rest are omitted, never silently hidden. */
export interface DirectoryListing {
  path: string;
  name: string;
  entries: DirectoryEntry[];
  truncated: boolean;
}

/** Result of a browser drop import: documents opened, and the
 * workspace listing when a single dropped folder became the
 * workspace. */
export interface ImportResult {
  opened: Stats[];
  workspace: DirectoryListing | null;
}

export const ENCODINGS = [
  "UTF-8",
  "UTF-8 BOM",
  "UTF-16 LE",
  "UTF-16 BE",
  "UTF-32 LE",
  "UTF-32 BE",
  "Windows-1252",
  "Windows-1258",
  "Shift_JIS",
  "GBK",
  "Big5",
  "EUC-KR",
] as const;

export type Encoding = (typeof ENCODINGS)[number];

/** Find results are capped here; the UI reports truncation. */
export const FIND_LIMIT = 1000;

/** Folder-search matches returned per search; totals stay true. */
export const FOLDER_SEARCH_LIMIT = 2000;

/** Literal folder-search options. Case folding is ASCII-only
 * in both backends, so positions stay exact. */
export interface FolderSearchOptions {
  caseSensitive: boolean;
  wholeWord: boolean;
}

/** One match in one file of the searched folder. */
export interface FolderMatch {
  path: string;
  /** Path relative to the searched root, "/" separated. */
  relativePath: string;
  line: number;
  column: number;
  endColumn: number;
  /** The matching line, trimmed and windowed when long. */
  preview: string;
  /** Character offset of the match inside `preview`. */
  previewColumn: number;
}

/** Folder-search outcome: capped matches, true totals. */
export interface FolderSearchResult {
  matches: FolderMatch[];
  total: number;
  /** Files with at least one match. */
  files: number;
  truncated: boolean;
  /** Files skipped for size or read errors. Binary files are
   * excluded silently: they are not text. */
  skippedFiles: number;
}

/** Language-server state for one document. `unsupported` means
 * no server owns this file type; `unavailable` carries the
 * install hint in `message`. */
export interface LspStatus {
  state: "ready" | "starting" | "unavailable" | "unsupported";
  server: string | null;
  language: string | null;
  message: string;
}

/** One published diagnostic, in editor columns. */
export interface LspDiagnostic {
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  severity: "error" | "warning" | "info";
  message: string;
  source: string | null;
}

/** One completion candidate. `range` is the span the insert
 * text replaces when the server gave a text edit. */
export interface LspCompletion {
  label: string;
  detail: string | null;
  kind: string | null;
  insertText: string;
  range: { line: number; startColumn: number; endColumn: number } | null;
}

export interface LspHover {
  /** Markdown as the server sent it. */
  text: string;
}

export interface LspLocation {
  path: string;
  line: number;
  column: number;
}

export interface Backend {
  kind: "tauri" | "memory";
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
}
