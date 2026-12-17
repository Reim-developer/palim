/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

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

/** Subsequence fuzzy score for the command palette; -1 is no match. */
export function fuzzyScore(query: string, label: string): number {
  const q = query.toLowerCase();
  const text = label.toLowerCase();
  if (!q) return 0;
  const direct = text.indexOf(q);
  if (direct !== -1) return 100 - direct;
  let score = 0;
  let at = 0;
  for (const ch of q) {
    const found = text.indexOf(ch, at);
    if (found === -1) return -1;
    score += found === at ? 3 : 1;
    at = found + 1;
  }
  return score;
}
