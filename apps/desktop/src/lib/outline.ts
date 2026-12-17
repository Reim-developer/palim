/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { Language, Parser, Query } from "web-tree-sitter";
import runtimeWasmUrl from "web-tree-sitter/web-tree-sitter.wasm?url";
import pythonWasmUrl from "tree-sitter-python/tree-sitter-python.wasm?url";
import pythonTags from "tree-sitter-python/queries/tags.scm?raw";
import javascriptWasmUrl from "tree-sitter-javascript/tree-sitter-javascript.wasm?url";
import javascriptTags from "tree-sitter-javascript/queries/tags.scm?raw";
import typescriptWasmUrl from "tree-sitter-typescript/tree-sitter-typescript.wasm?url";
import tsxWasmUrl from "tree-sitter-typescript/tree-sitter-tsx.wasm?url";
import typescriptTags from "tree-sitter-typescript/queries/tags.scm?raw";
import { clamp, fileName } from "@/lib/format";
import type { OutlineEntry, OutlineKind } from "@/lib/format";

/* Outline from tree-sitter grammars (WASM), not regex.
 *
 * Each supported language ships its grammar as a .wasm asset
 * and its upstream tags query; definitions are the query's
 * @definition.* captures paired with @name. Grammars load
 * lazily on first use and stay cached. Python, JavaScript,
 * and TypeScript (including TSX/JSX) are supported first;
 * other file types report no grammar instead of guessing.
 * LSP document symbols replace this source later. */

export type OutlineLanguage = "python" | "javascript" | "typescript" | "tsx";

const EXTENSIONS: Record<string, OutlineLanguage> = {
  py: "python",
  pyi: "python",
  js: "javascript",
  mjs: "javascript",
  cjs: "javascript",
  jsx: "tsx",
  ts: "typescript",
  mts: "typescript",
  cts: "typescript",
  tsx: "tsx",
};

/* Upstream JavaScript tags only mark exported assignments as
 * constants. A const declaration with a non-callable value is
 * the outline constant users expect; const functions and
 * classes keep their more specific definition kind. */
const JAVASCRIPT_CONSTANTS = `
(lexical_declaration
  "const"
  (variable_declarator
    name: (identifier) @name
    value: [
      (number)
      (string)
      (template_string)
      (true)
      (false)
      (null)
      (undefined)
      (array)
      (object)
      (binary_expression)
      (call_expression)
      (new_expression)
      (member_expression)
      (identifier)
      (regex)
      (unary_expression)
      (parenthesized_expression)
    ])) @definition.constant
`;

const GRAMMARS: Record<
  OutlineLanguage,
  { wasmUrl: string; tagsQuery: string }
> = {
  python: { wasmUrl: pythonWasmUrl, tagsQuery: pythonTags },
  javascript: {
    wasmUrl: javascriptWasmUrl,
    tagsQuery: `${javascriptTags}\n${JAVASCRIPT_CONSTANTS}`,
  },
  typescript: {
    wasmUrl: typescriptWasmUrl,
    tagsQuery: `${javascriptTags}\n${typescriptTags}\n${JAVASCRIPT_CONSTANTS}`,
  },
  tsx: {
    wasmUrl: tsxWasmUrl,
    tagsQuery: `${javascriptTags}\n${typescriptTags}\n${JAVASCRIPT_CONSTANTS}`,
  },
};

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

/** Tree-sitter language for a path, or null when no grammar ships. */
export function outlineLanguage(
  pathOrName: string | null | undefined,
): OutlineLanguage | null {
  if (!pathOrName) return null;
  const name = fileName(pathOrName).toLowerCase();
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return null;
  return EXTENSIONS[name.slice(dot + 1)] ?? null;
}

/* Vite serves WASM by URL in the webview; under Node (tests)
 * the same import is a root-relative path the loader must open
 * from disk. */
function resolveWasm(url: string): string {
  const proc = (
    globalThis as { process?: { cwd?: () => string; versions?: { node?: string } } }
  ).process;
  if (proc?.versions?.node && url.startsWith("/")) {
    return `${proc.cwd?.() ?? ""}${url}`;
  }
  return url;
}

let runtimeReady: Promise<void> | null = null;
const loaded = new Map<
  OutlineLanguage,
  Promise<{ language: Language; query: Query }>
>();

function loadGrammar(
  id: OutlineLanguage,
): Promise<{ language: Language; query: Query }> {
  let pending = loaded.get(id);
  if (!pending) {
    pending = (async () => {
      runtimeReady ??= Parser.init({
        locateFile: () => resolveWasm(runtimeWasmUrl),
      });
      await runtimeReady;
      const grammar = GRAMMARS[id];
      const language = await Language.load(resolveWasm(grammar.wasmUrl));
      return { language, query: new Query(language, grammar.tagsQuery) };
    })();
    loaded.set(id, pending);
  }
  return pending;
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
  const { language, query } = await loadGrammar(id);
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
    const seen = new Set<string>();
    const entries: OutlineEntry[] = [];
    for (const entry of found) {
      const key = `${entry.line}:${entry.column}:${entry.label}`;
      if (seen.has(key)) continue;
      seen.add(key);
      const parents = found.filter(
        (other) =>
          other !== entry &&
          (other.line < entry.line ||
            (other.line === entry.line && other.column < entry.column)) &&
          (other.endLine > entry.endLine ||
            (other.endLine === entry.endLine &&
              other.endColumn >= entry.endColumn)),
      );
      const parent = parents.sort(
        (a, b) => b.line - a.line || b.column - a.column,
      )[0];
      entries.push({
        line: entry.line,
        level: clamp(1 + parents.length, 1, 6),
        /* Python tags call every def a function; a def whose
         * immediate container is a type is a method. */
        kind:
          entry.kind === "function" &&
          (parent?.kind === "class" || parent?.kind === "interface")
            ? "method"
            : entry.kind,
        label: entry.label,
      });
    }
    return entries;
  } finally {
    tree.delete();
    parser.delete();
  }
}
