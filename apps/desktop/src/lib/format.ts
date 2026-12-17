/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { byLengthAsc, byStartAsc, Fzf } from "fzf";

export interface Pos {
  line: number;
  column: number;
}

export interface SelectionRange {
  start: Pos;
  end: Pos;
}

export type OutlineKind =
  | "class"
  | "interface"
  | "function"
  | "method"
  | "constant"
  | "module"
  | "definition";

export interface OutlineEntry {
  line: number;
  level: number;
  kind: OutlineKind;
  label: string;
}

export function charLength(text: string): number {
  return Array.from(text).length;
}

export function clamp(value: number, low: number, high: number): number {
  return Math.max(low, Math.min(high, value));
}

/** Lazy line window bounds: the webview fetches and renders at
 * most this many lines, however tall the window is, and at
 * least this many so short windows still scroll smoothly. */
export const MIN_WINDOW_LINES = 25;
export const MAX_WINDOW_LINES = 50;

export function windowLines(visible: number): number {
  if (!Number.isFinite(visible)) return 40;
  return clamp(Math.floor(visible), MIN_WINDOW_LINES, MAX_WINDOW_LINES);
}

export function fileName(path: string): string {
  return path.split(/[\\/]/).pop() ?? path;
}

export function selectionRange(
  anchor: Pos | null,
  cursor: Pos,
): SelectionRange | null {
  if (!anchor) return null;
  if (anchor.line === cursor.line && anchor.column === cursor.column) {
    return null;
  }
  const anchorFirst =
    anchor.line < cursor.line ||
    (anchor.line === cursor.line && anchor.column < cursor.column);
  return anchorFirst
    ? { start: anchor, end: cursor }
    : { start: cursor, end: anchor };
}

/** Fuzzy ranking for the command palette, by the fzf
 * algorithm (the fzf package) rather than a local subsequence
 * score. An empty query keeps the original order. */
export function fuzzyRank<T>(
  query: string,
  items: readonly T[],
  label: (item: T) => string,
): T[] {
  const trimmed = query.trim();
  if (!trimmed) return [...items];
  const wrapped = items.map((item) => ({ item, label: label(item) }));
  return new Fzf(wrapped, {
    selector: (entry) => entry.label,
    casing: "case-insensitive",
    tiebreakers: [byStartAsc, byLengthAsc],
  })
    .find(trimmed)
    .map((result) => result.item.item);
}
