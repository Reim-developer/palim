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

export interface OutlineEntry {
  line: number;
  level: number;
  kind: string;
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

/** Headings and Rust-style definitions in the first window of lines. */
export function extractOutline(lines: readonly string[]): OutlineEntry[] {
  const outline: OutlineEntry[] = [];
  lines.forEach((text, line) => {
    const heading = text.match(/^(#{1,6})\s+(.*)$/);
    if (heading?.[1] && heading[2] !== undefined) {
      outline.push({
        line,
        level: heading[1].length,
        kind: "§",
        label: heading[2],
      });
      return;
    }
    const definition = text.match(
      /^\s*(?:pub\s+)?(?:fn|struct|enum|trait|impl)\s+([A-Za-z_][A-Za-z0-9_]*)/,
    );
    if (definition?.[1]) {
      outline.push({ line, level: 1, kind: "ƒ", label: definition[1] });
    }
  });
  return outline;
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
