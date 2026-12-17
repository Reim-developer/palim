/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { tokenize } from "@palim/editor-core";
import type { Match, TokenizeLanguage } from "@palim/editor-core";
import type { Diagnostic } from "@palim/settings";
import { charLength } from "@/lib/format";
import type { Pos, SelectionRange } from "@/lib/format";

/* One line body as renderable segments: syntax tinting, selection,
 * and find matches as classes, the caret spliced in at the cursor
 * column. Pure, so the editor surface only maps segments to spans. */

export type LineSegment =
  | { kind: "text"; text: string; className: string; title?: string }
  | { kind: "caret" };

/** One syntax span on a line, in character columns. */
export interface SyntaxSpan {
  start: number;
  end: number;
  className: string;
}

export interface LineBodyInput {
  text: string;
  lineNo: number;
  cursor: Pos;
  selection: SelectionRange | null;
  matches: readonly Match[];
  matchQuery: string;
  diagnostics?: readonly Diagnostic[];
  language?: TokenizeLanguage;
  /* Tree-sitter spans for this line. When present (even empty,
   * while the grammar loads) they replace regex tinting. */
  syntax?: readonly SyntaxSpan[] | undefined;
}

export function buildLineSegments(input: LineBodyInput): LineSegment[] {
  const { text, lineNo, cursor, selection, matches, matchQuery } = input;
  const diagnostics = (input.diagnostics ?? []).filter(
    (diagnostic) =>
      lineNo >= diagnostic.line && lineNo <= diagnostic.endLine,
  );
  const diagnosticAt = (col: number): Diagnostic | undefined =>
    diagnostics.find(
      (diagnostic) =>
        (lineNo > diagnostic.line || col >= diagnostic.column) &&
        (lineNo < diagnostic.endLine || col < diagnostic.endColumn),
    );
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
    const diagnostic = diagnosticAt(col);
    if (diagnostic) {
      classes.push(
        diagnostic.severity === "warning"
          ? "diag-warning"
          : diagnostic.severity === "info"
            ? "diag-info"
            : "diag-error",
      );
    }
    return classes;
  };

  const synClass: string[] = new Array<string>(chars.length).fill("");
  if (input.syntax) {
    for (const span of input.syntax) {
      for (
        let col = Math.max(0, span.start);
        col < Math.min(chars.length, span.end);
        col += 1
      ) {
        synClass[col] = span.className;
      }
    }
  } else if (!isHeading) {
    let col = 0;
    for (const token of tokenize(text, input.language ?? "generic")) {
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
  let runTitle: string | undefined = undefined;
  const flush = (): void => {
    if (!run) return;
    const segment: LineSegment =
      runTitle === undefined
        ? { kind: "text", text: run, className: runClass ?? "" }
        : { kind: "text", text: run, className: runClass ?? "", title: runTitle };
    segments.push(segment);
    run = "";
  };
  for (let col = 0; col <= chars.length; col += 1) {
    if (col === caretAt) {
      flush();
      segments.push({ kind: "caret" });
      runClass = null;
      runTitle = undefined;
    }
    if (col === chars.length) break;
    const cls = [synClass[col] ?? "", ...overlayAt(col)]
      .filter(Boolean)
      .join(" ");
    const title = diagnosticAt(col)?.message;
    if (cls !== runClass || title !== runTitle) {
      flush();
      runClass = cls;
      runTitle = title;
    }
    run += chars[col] ?? "";
  }
  flush();
  if (chars.length === 0 && caretAt !== 0) {
    segments.push({ kind: "text", text: " ", className: "" });
  }
  return segments;
}
