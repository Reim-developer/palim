/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The backend contract shared by the Tauri core and the in-memory
 * preview. The document never lives in the webview under Tauri:
 * the Rust core owns the piece table, journal, and undo history,
 * and the UI renders a virtualized window of lines fetched per
 * frame. Stats field names are snake_case because that is the
 * shape the Rust commands return; the memory backend mirrors it
 * exactly so the UI cannot tell the two apart except by kind. */

export interface Stats {
  path: string;
  bytes: number;
  /** At least 1: an empty document is one empty line, and a
   * trailing newline adds a final empty line. Both backends
   * report the same count for the same text. */
  lines: number;
  dirty: boolean;
  recovered_transactions: number;
  torn_tail: boolean;
  can_undo: boolean;
  can_redo: boolean;
  encoding: string;
  detection: string;
  decode_errors: boolean;
  line_ending: string;
}

export interface Match {
  line: number;
  column: number;
  offset: number;
}

/** Alias that reads better next to the DOM lib's own names. */
export type FindMatch = Match;

export interface ReplaceResult {
  stats: Stats;
  replaced: number;
}

/** A seeded sample document for the browser preview. */
export interface SampleDoc {
  name: string;
  path: string;
  text: string;
}

/** What the tab strip and file panel need to know about a document. */
export interface DocumentSummary {
  name: string;
  path: string;
}

export type EncodingMode = "reopen" | "convert";

/** Settings scope: user (~/.palim) or workspace (<root>/.palim). */
export type SettingsScope = "user" | "workspace";

/** One settings document as loaded. Missing files load empty. */
export interface SettingsFile {
  scope: SettingsScope;
  path: string;
  text: string;
  exists: boolean;
}

export interface SettingsFiles {
  user: SettingsFile;
  workspace: SettingsFile;
}

export type LineEnding = "LF" | "CRLF";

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

export interface Backend {
  kind: "tauri" | "memory";
  /** Open documents; only the memory backend tracks several. */
  docs?: DocumentSummary[];
  /** Switch the active memory document. Synchronous: no I/O. */
  activate?(name: string): Stats;
  open(path: string): Promise<Stats>;
  getLines(start: number, count: number): Promise<string[]>;
  insert(line: number, column: number, text: string): Promise<Stats>;
  deleteRange(
    startLine: number,
    startColumn: number,
    endLine: number,
    endColumn: number,
  ): Promise<Stats>;
  undo(): Promise<Stats>;
  redo(): Promise<Stats>;
  save(): Promise<Stats>;
  find(query: string): Promise<Match[]>;
  setEncoding(encoding: string, mode: EncodingMode): Promise<Stats>;
  setLineEnding(lineEnding: string): Promise<Stats>;
  replaceAll(query: string, replacement: string): Promise<ReplaceResult>;
  /** Both settings documents. The hint is the open document path,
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
