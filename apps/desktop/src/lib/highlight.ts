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
 * count characters. Convert per line, cached by the caller. */
function byteToChar(line: string, byteColumn: number): number {
  if (byteColumn <= 0) return 0;
  const bytes = new TextEncoder().encode(line);
  if (byteColumn >= bytes.length) return Array.from(line).length;
  return Array.from(new TextDecoder().decode(bytes.slice(0, byteColumn)))
    .length;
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
    for (const capture of query.captures(tree.rootNode)) {
      const className = captureClass(capture.name);
      if (!className) continue;
      const { startPosition: start, endPosition: end } = capture.node;
      const size = capture.node.endIndex - capture.node.startIndex;
      for (let line = start.row; line <= end.row; line += 1) {
        const text = lines[line] ?? "";
        spans.push({
          line,
          size,
          className,
          start:
            line === start.row ? byteToChar(text, start.column) : 0,
          end:
            line === end.row
              ? byteToChar(text, end.column)
              : Array.from(text).length,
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
