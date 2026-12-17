/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { ENCODINGS, SAMPLE_DOCS, createBackend } from "@palim/editor-core";
import type { Backend, DocumentSummary, Stats } from "@palim/editor-core";

/* View shape for backend stats.
 *
 * The document never lives in the webview under Tauri: the Rust
 * core owns the piece table, journal, and undo history, and the UI
 * renders a virtualized window of lines fetched per frame. In a
 * plain browser the in-memory backend serves the sample documents;
 * editing, undo, find, and tabs behave identically, only
 * durability differs, and the status bar says so.
 *
 * Stats arrive in the Tauri command shape (snake_case); they are
 * normalized once here so components only see camelCase. */

export interface StatsView {
  path: string;
  bytes: number;
  lines: number;
  dirty: boolean;
  recoveredTransactions: number;
  tornTail: boolean;
  canUndo: boolean;
  canRedo: boolean;
  encoding: string;
  detection: string;
  decodeErrors: boolean;
  lineEnding: string;
}

export type DocEntry = DocumentSummary;

export function normalizeStats(stats: Stats): StatsView {
  return {
    path: stats.path,
    bytes: stats.bytes,
    lines: Math.max(1, stats.lines),
    dirty: stats.dirty,
    recoveredTransactions: stats.recovered_transactions,
    tornTail: stats.torn_tail,
    canUndo: stats.can_undo,
    canRedo: stats.can_redo,
    encoding: stats.encoding || "UTF-8",
    detection: stats.detection,
    decodeErrors: stats.decode_errors,
    lineEnding: stats.line_ending || "LF",
  };
}

export const ENCODING_NAMES: readonly string[] = ENCODINGS;

export const SAMPLE_DOC_ENTRIES: DocEntry[] = SAMPLE_DOCS.map((doc) => ({
  name: doc.name,
  path: doc.path,
}));

/** The one backend instance: editor and settings share it, so the
 * preview's in-memory documents are the same documents. */
export const backend: Backend = createBackend();
