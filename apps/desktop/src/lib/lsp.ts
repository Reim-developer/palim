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
