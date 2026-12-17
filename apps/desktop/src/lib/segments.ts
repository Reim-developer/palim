/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { tokenize } from "@palim/editor-core";
import type { Match } from "@palim/editor-core";
import { charLength } from "@/lib/format";
import type { Pos, SelectionRange } from "@/lib/format";

/* One line body as renderable segments: syntax tinting, selection,
 * and find matches as classes, the caret spliced in at the cursor
 * column. Pure, so the editor surface only maps segments to spans. */

export type LineSegment =
  | { kind: "text"; text: string; className: string }
  | { kind: "caret" };

export interface LineBodyInput {
  text: string;
  lineNo: number;
  cursor: Pos;
  selection: SelectionRange | null;
  matches: readonly Match[];
  matchQuery: string;
}

export function buildLineSegments(input: LineBodyInput): LineSegment[] {
  const { text, lineNo, cursor, selection, matches, matchQuery } = input;
  const chars = Array.from(text);
  const isHeading = /^#{1,6}\s/.test(text);
  const lineMatches = matchQuery
    ? matches.filter((match) => match.line === lineNo)
    : [];
  const queryLength = charLength(matchQuery);

  const overlayAt = (col: number): string[] => {
    const classes: string[] = [];
    if (isHeading) classes.push("syn-heading");
    if (
      selection &&
      ((lineNo > selection.start.line && lineNo < selection.end.line) ||
        (lineNo === selection.start.line &&
          lineNo === selection.end.line &&
          col >= selection.start.column &&
          col < selection.end.column) ||
        (lineNo === selection.start.line &&
          lineNo < selection.end.line &&
          col >= selection.start.column) ||
        (lineNo === selection.end.line &&
          lineNo > selection.start.line &&
          col < selection.end.column))
    ) {
      classes.push("sel");
    }
    if (
      lineMatches.some(
        (match) => col >= match.column && col < match.column + queryLength,
      )
    ) {
      classes.push("match");
    }
    return classes;
  };

  const synClass: string[] = new Array<string>(chars.length).fill("");
  if (!isHeading) {
    let col = 0;
    for (const token of tokenize(text)) {
      const length = charLength(token.text);
      for (let i = 0; i < length && col + i < chars.length; i += 1) {
        synClass[col + i] = token.cls;
      }
      col += length;
    }
  }

  const caretAt =
    lineNo === cursor.line ? Math.min(cursor.column, chars.length) : -1;
  const segments: LineSegment[] = [];
  let run = "";
  let runClass: string | null = null;
  const flush = (): void => {
    if (!run) return;
    segments.push({ kind: "text", text: run, className: runClass ?? "" });
    run = "";
  };
  for (let col = 0; col <= chars.length; col += 1) {
    if (col === caretAt) {
      flush();
      segments.push({ kind: "caret" });
      runClass = null;
    }
    if (col === chars.length) break;
    const cls = [synClass[col] ?? "", ...overlayAt(col)]
      .filter(Boolean)
      .join(" ");
    if (cls !== runClass) {
      flush();
      runClass = cls;
    }
    run += chars[col] ?? "";
  }
  flush();
  if (chars.length === 0 && caretAt !== 0) {
    segments.push({ kind: "text", text: " ", className: "" });
  }
  return segments;
}
