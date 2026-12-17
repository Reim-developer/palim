/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Literal folder search over decoded texts, shared by the
 * preview backend. The desktop searches in Rust with memmem;
 * this is the same contract over the preview's virtual tree:
 * ASCII case folding, whole-word boundaries, capped matches
 * with true totals, and previews windowed around the match. */

import { FOLDER_SEARCH_LIMIT } from "./types";
import type {
  FolderMatch,
  FolderSearchOptions,
  FolderSearchResult,
} from "./types";

/** One decoded file offered to the search. */
export interface FolderSearchEntry {
  path: string;
  relativePath: string;
  text: string;
}

const PREVIEW_LIMIT = 240;

/* ASCII folding preserves positions exactly, as in Rust;
 * non-ASCII case pairs need a sensitive search. */
const foldAscii = (text: string): string =>
  text.replace(/[A-Z]/g, (ch) => ch.toLowerCase());

const isWordChar = (ch: string | undefined): boolean =>
  ch !== undefined && /[\p{L}\p{N}_]/u.test(ch);

/** Preview for one match: leading whitespace trimmed, long
 * lines windowed around the match, match offset inside it. */
function previewFor(
  line: string,
  column: number,
): { preview: string; previewColumn: number } {
  const trimmed = line.trimStart();
  const trimmedChars =
    Array.from(line).length - Array.from(trimmed).length;
  const at = Math.max(0, column - trimmedChars);
  const chars = Array.from(trimmed);
  if (chars.length <= PREVIEW_LIMIT) {
    return { preview: trimmed, previewColumn: at };
  }
  const start = Math.min(
    Math.max(0, at - 80),
    chars.length - PREVIEW_LIMIT,
  );
  const end = start + PREVIEW_LIMIT;
  const preview =
    (start > 0 ? "…" : "") +
    chars.slice(start, end).join("") +
    (end < chars.length ? "…" : "");
  return { preview, previewColumn: at - start + (start > 0 ? 1 : 0) };
}

/** Searches decoded entries for the literal query. Entries are
 * searched in the order given; matches come back sorted by
 * relative path, line, and column. */
export function searchEntries(
  entries: readonly FolderSearchEntry[],
  query: string,
  options: FolderSearchOptions,
): FolderSearchResult {
  const matches: FolderMatch[] = [];
  let total = 0;
  let files = 0;
  if (!query) {
    return { matches, total, files, truncated: false, skippedFiles: 0 };
  }
  const needle = options.caseSensitive ? query : foldAscii(query);
  const queryChars = Array.from(query).length;
  for (const entry of entries) {
    let count = 0;
    const lines = entry.text.split("\n");
    lines.forEach((rawLine, line) => {
      const text = rawLine.endsWith("\r") ? rawLine.slice(0, -1) : rawLine;
      const haystack = options.caseSensitive ? text : foldAscii(text);
      let from = 0;
      for (;;) {
        const at = haystack.indexOf(needle, from);
        if (at === -1) break;
        from = at + Math.max(1, needle.length);
        if (options.wholeWord) {
          const before = Array.from(text.slice(0, at)).at(-1);
          const after = Array.from(text.slice(at + needle.length))[0];
          if (isWordChar(before) || isWordChar(after)) continue;
        }
        count += 1;
        total += 1;
        if (matches.length >= FOLDER_SEARCH_LIMIT) continue;
        const column = Array.from(text.slice(0, at)).length;
        const { preview, previewColumn } = previewFor(text, column);
        matches.push({
          path: entry.path,
          relativePath: entry.relativePath,
          line,
          column,
          endColumn: column + queryChars,
          preview,
          previewColumn,
        });
      }
    });
    if (count > 0) files += 1;
  }
  matches.sort(
    (left, right) =>
      left.relativePath.localeCompare(right.relativePath) ||
      left.line - right.line ||
      left.column - right.column,
  );
  return {
    matches,
    total,
    files,
    truncated: total > matches.length,
    skippedFiles: 0,
  };
}
