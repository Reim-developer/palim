/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Document, workspace, settings, and search shapes. */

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
