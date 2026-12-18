/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Pure helpers for language-server results: snippet flattening
 * and the word span a completion replaces when the server gave
 * no text edit. Palim does not advertise snippet support, but a
 * server may still send placeholders; inserting `$0` literally
 * would be a bug the user has to delete by hand. */

import type { LspApplySummary, LspSignatureHelp } from "@palim/editor-core";

/** Flattens LSP snippet syntax to the text it stands for:
 * `$1` and `$0` vanish, `${1:placeholder}` keeps the
 * placeholder, `${1|a,b|}` keeps the first choice. */
export function stripSnippet(text: string): string {
  return text
    .replace(/\$\{\d+\|([^,|}]*)(?:,[^|}]*)?\|\}/g, "$1")
    .replace(/\$\{\d+:([^}]*)\}/g, "$1")
    .replace(/\$\{\d+\}/g, "")
    .replace(/\$\d+/g, "")
    .replace(/\\\$/g, "$");
}

const WORD = /[\p{L}\p{N}_]/u;

/** Word span around a column, in character columns. The end is
 * the cursor when it sits inside or right after a word, which
 * is the span completion replaces. */
export function wordRangeAt(
  line: string,
  column: number,
): { start: number; end: number } {
  const chars = Array.from(line);
  let start = Math.min(column, chars.length);
  while (start > 0 && WORD.test(chars[start - 1] ?? "")) start -= 1;
  let end = Math.min(column, chars.length);
  while (end < chars.length && WORD.test(chars[end] ?? "")) end += 1;
  return { start, end };
}

/** Hover markdown flattened for a plain tooltip: fence markers
 * drop, the code inside stays. */
export function hoverPlainText(markdown: string): string {
  return markdown
    .replace(/^```[^\n]*$/gm, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}


/** Signature label split around the active parameter, for
 * highlighting. Character offsets, so astral characters in
 * the label do not shift the highlight. */
export function signatureSegments(help: LspSignatureHelp): {
  before: string;
  active: string;
  after: string;
} {
  const signature = help.signatures[help.activeSignature];
  if (!signature) return { before: "", active: "", after: "" };
  const chars = Array.from(signature.label);
  const parameter =
    help.activeParameter === null
      ? undefined
      : signature.parameters[help.activeParameter];
  if (!parameter || parameter.start === null || parameter.end === null) {
    return { before: signature.label, active: "", after: "" };
  }
  return {
    before: chars.slice(0, parameter.start).join(""),
    active: chars.slice(parameter.start, parameter.end).join(""),
    after: chars.slice(parameter.end).join(""),
  };
}

/** One line describing an applied workspace edit. Open files
 * stay dirty in the editor; files that were not open were
 * saved, and the message says which happened. */
export function applySummaryText(
  verb: string,
  summary: LspApplySummary,
): string {
  if (summary.edits === 0) return `${verb}: no changes`;
  const edits = `${summary.edits} edit${summary.edits === 1 ? "" : "s"}`;
  const files = `${summary.files} file${summary.files === 1 ? "" : "s"}`;
  const saved =
    summary.savedFiles > 0
      ? `; ${summary.savedFiles} saved to disk, open files unsaved`
      : "";
  return `${verb}: ${edits} in ${files}${saved}`;
}

/** Combined summary of an action that ran both its edit
 * and its command. Counts add; a file touched by both
 * halves counts in each, which the summary text tolerates
 * better than claiming a precision it does not have. */
export function mergeApplySummaries(
  first: LspApplySummary,
  second: LspApplySummary,
): LspApplySummary {
  return {
    files: first.files + second.files,
    edits: first.edits + second.edits,
    savedFiles: first.savedFiles + second.savedFiles,
  };
}

/** File name for a location list row; the full path is the
 * row title, shown once on hover, not repeated per row. */
export function locationFileName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}
