/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { ENCODINGS, createBackend } from "@palim/editor-core";
import type {
  Backend,
  DocumentKind,
  DocumentSummary,
  Stats,
} from "@palim/editor-core";

/* View shape for backend stats.
 *
 * The document never lives in the webview under Tauri: the Rust
 * core owns the piece table, journal, and undo history, and the UI
 * renders a virtualized window of lines fetched per frame. In a
 * plain browser the in-memory backend serves picked files;
 * editing, undo, find, and tabs behave identically, only
 * durability differs, and the status bar says so.
 *
 * Stats arrive in the Tauri command shape (snake_case); they are
 * normalized once here so components only see camelCase. */

export interface StatsView {
  id: number;
  kind: DocumentKind;
  imageMime: string | null;
  name: string;
  path: string | null;
  bytes: number;
  lines: number;
  dirty: boolean;
  journaled: boolean;
  recoveredTransactions: number;
  tornTail: boolean;
  recoveryConflict: boolean;
  exists: boolean;
  undoDepth: number;
  redoDepth: number;
  encoding: string;
  detection: string;
  decodeErrors: boolean;
  lineEnding: string;
}

export type DocEntry = DocumentSummary;

export function normalizeStats(stats: Stats): StatsView {
  return {
    id: stats.id,
    kind: stats.kind,
    imageMime: stats.image_mime,
    name: stats.name,
    path: stats.path,
    bytes: stats.bytes,
    lines: stats.lines,
    dirty: stats.dirty,
    journaled: stats.journaled,
    recoveredTransactions: stats.recovered_transactions,
    tornTail: stats.torn_tail,
    recoveryConflict: stats.recovery_conflict,
    exists: stats.exists,
    undoDepth: stats.undo_depth,
    redoDepth: stats.redo_depth,
    encoding: stats.encoding,
    detection: stats.detection,
    decodeErrors: stats.decode_errors,
    lineEnding: stats.line_ending,
  };
}

export const ENCODING_NAMES: readonly string[] = ENCODINGS;

/** The one backend instance: editor and settings share it, so the
 * preview's in-memory documents are the same documents. */
export const backend: Backend = createBackend();
