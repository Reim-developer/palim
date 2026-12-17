/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { Parser } from "web-tree-sitter";
import type { SyntaxSpan } from "@/lib/segments";
import { loadQuery, treeSitterLanguage } from "@/lib/treesitter";

/* Basic syntax highlighting from upstream tree-sitter
 * highlights queries, replacing regex tinting for Python,
 * JavaScript, and TypeScript. Only the visible window is
 * parsed; a construct opened above the window (a block
 * comment or template string) tints from its next line
 * until the window includes its start. */

const CAPTURE_CLASSES: Record<string, string> = {
  keyword: "syn-keyword",
  string: "syn-string",
  number: "syn-number",
  comment: "syn-comment",
  function: "syn-function",
  constructor: "syn-type",
  type: "syn-type",
  constant: "syn-constant",
  property: "syn-property",
  operator: "syn-operator",
  punctuation: "syn-punct",
  variable: "syn-variable",
  tag: "syn-keyword",
  attribute: "syn-property",
  escape: "syn-constant",
};

function captureClass(name: string): string {
  const root = name.split(".")[0] ?? "";
  return CAPTURE_CLASSES[root] ?? "";
}

/* Tree-sitter columns are UTF-8 byte offsets; editor columns
 * count characters. ASCII lines (the common case) convert by
 * identity; other lines encode once and cache the byte offset
 * of every character, instead of re-encoding the line for
 * every capture. */
const encoder = new TextEncoder();
function byteOffsets(line: string): number[] | null {
  let ascii = true;
  for (let index = 0; index < line.length; index += 1) {
    if (line.charCodeAt(index) > 0x7f) {
      ascii = false;
      break;
    }
  }
  if (ascii) return null;
  const offsets = [0];
  let bytes = 0;
  for (const char of line) {
    bytes += encoder.encode(char).length;
    offsets.push(bytes);
  }
  return offsets;
}
function byteToChar(
  offsets: number[] | null,
  lineLength: number,
  byteColumn: number,
): number {
  if (byteColumn <= 0) return 0;
  if (!offsets) return Math.min(byteColumn, lineLength);
  let low = 0;
  let high = offsets.length - 1;
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if ((offsets[mid] ?? 0) <= byteColumn) low = mid;
    else high = mid - 1;
  }
  return low;
}

/**
 * Highlight spans per line for `lines`, or null when no
 * grammar ships for the file type.
 */
export async function highlightLines(
  lines: readonly string[],
  pathOrName: string | null | undefined,
): Promise<SyntaxSpan[][] | null> {
  const id = treeSitterLanguage(pathOrName);
  if (!id) return null;
  const { language, query } = await loadQuery(id, "highlights");
  const parser = new Parser();
  parser.setLanguage(language);
  const tree = parser.parse(lines.join("\n"));
  if (!tree) return lines.map(() => []);
  try {
    interface Span extends SyntaxSpan {
      line: number;
      size: number;
    }
    const spans: Span[] = [];
    const offsetsByLine = lines.map(byteOffsets);
    const lengths = lines.map((line) => Array.from(line).length);
    for (const capture of query.captures(tree.rootNode)) {
      const className = captureClass(capture.name);
      if (!className) continue;
      const { startPosition: start, endPosition: end } = capture.node;
      const size = capture.node.endIndex - capture.node.startIndex;
      for (let line = start.row; line <= end.row; line += 1) {
          spans.push({
          line,
          size,
          className,
          start:
            line === start.row
              ? byteToChar(offsetsByLine[line] ?? null, lengths[line] ?? 0, start.column)
              : 0,
          end:
            line === end.row
              ? byteToChar(offsetsByLine[line] ?? null, lengths[line] ?? 0, end.column)
              : (lengths[line] ?? 0),
        });
      }
    }
    /* Larger spans first, so inner captures (an escape inside
     * a string, a parameter inside a signature) win. */
    spans.sort((a, b) => b.size - a.size);
    const byLine: SyntaxSpan[][] = lines.map(() => []);
    for (const span of spans) {
      byLine[span.line]?.push({
        start: span.start,
        end: span.end,
        className: span.className,
      });
    }
    return byLine;
  } finally {
    tree.delete();
    parser.delete();
  }
}
