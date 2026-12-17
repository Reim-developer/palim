/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { Parser } from "web-tree-sitter";
import { clamp } from "@/lib/format";
import type { OutlineEntry, OutlineKind } from "@/lib/format";
import { loadQuery, treeSitterLanguage } from "@/lib/treesitter";
import type { TreeSitterLanguage } from "@/lib/treesitter";

/* Outline from tree-sitter tags queries, not regex. Definitions
 * are the query's @definition.* captures paired with @name.
 * LSP document symbols replace this source later. */

export type OutlineLanguage = TreeSitterLanguage;
export const outlineLanguage = treeSitterLanguage;

const OUTLINE_KINDS = new Set<OutlineKind>([
  "class",
  "interface",
  "function",
  "method",
  "constant",
  "module",
]);

function outlineKind(captureName: string): OutlineKind {
  const kind = captureName.slice("definition.".length) as OutlineKind;
  return OUTLINE_KINDS.has(kind) ? kind : "definition";
}

/**
 * Definitions in `text` for the file at `pathOrName`, in source
 * order, nested by containment. Returns null when no grammar
 * ships for the file type.
 */
export async function extractOutline(
  text: string,
  pathOrName: string | null | undefined,
): Promise<OutlineEntry[] | null> {
  const id = outlineLanguage(pathOrName);
  if (!id) return null;
  const { language, query } = await loadQuery(id, "tags");
  const parser = new Parser();
  parser.setLanguage(language);
  const tree = parser.parse(text);
  if (!tree) return [];
  try {
    interface Found {
      line: number;
      column: number;
      endLine: number;
      endColumn: number;
      kind: OutlineKind;
      label: string;
    }
    const found: Found[] = [];
    for (const match of query.matches(tree.rootNode)) {
      const definition = match.captures.find((capture) =>
        capture.name.startsWith("definition."),
      );
      const name = match.captures.find((capture) => capture.name === "name");
      if (!definition || !name || !name.node.text) continue;
      found.push({
        line: definition.node.startPosition.row,
        column: definition.node.startPosition.column,
        endLine: definition.node.endPosition.row,
        endColumn: definition.node.endPosition.column,
        kind: outlineKind(definition.name),
        label: name.node.text,
      });
    }
    found.sort((a, b) => a.line - b.line || a.column - b.column);
    /* Containment nesting with a stack sweep: entries arrive
     * in source order, so the open containers of each entry
     * are exactly the stack after popping closed ones. The
     * previous filter-and-sort per entry was O(n^2) in both
     * time and allocations on symbol-dense files. */
    const entries: OutlineEntry[] = [];
    const stack: Found[] = [];
    let previousKey = "";
    for (const entry of found) {
      const key = `${entry.line}:${entry.column}:${entry.label}`;
      if (key === previousKey) continue;
      previousKey = key;
      while (stack.length > 0) {
        const top = stack[stack.length - 1];
        if (
          top &&
          (top.endLine > entry.endLine ||
            (top.endLine === entry.endLine &&
              top.endColumn >= entry.endColumn))
        ) {
          break;
        }
        stack.pop();
      }
      const parent = stack[stack.length - 1];
      entries.push({
        line: entry.line,
        level: clamp(1 + stack.length, 1, 6),
        /* Python tags call every def a function; a def whose
         * immediate container is a type is a method. */
        kind:
          entry.kind === "function" &&
          (parent?.kind === "class" || parent?.kind === "interface")
            ? "method"
            : entry.kind,
        label: entry.label,
      });
      stack.push(entry);
    }
    return entries;
  } finally {
    tree.delete();
    parser.delete();
  }
}
