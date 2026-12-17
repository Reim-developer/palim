/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { Language, Parser, Query } from "web-tree-sitter";
import runtimeWasmUrl from "web-tree-sitter/web-tree-sitter.wasm?url";
import pythonWasmUrl from "tree-sitter-python/tree-sitter-python.wasm?url";
import pythonTags from "tree-sitter-python/queries/tags.scm?raw";
import pythonHighlights from "tree-sitter-python/queries/highlights.scm?raw";
import javascriptWasmUrl from "tree-sitter-javascript/tree-sitter-javascript.wasm?url";
import javascriptTags from "tree-sitter-javascript/queries/tags.scm?raw";
import javascriptHighlights from "tree-sitter-javascript/queries/highlights.scm?raw";
import javascriptJsxHighlights from "tree-sitter-javascript/queries/highlights-jsx.scm?raw";
import typescriptWasmUrl from "tree-sitter-typescript/tree-sitter-typescript.wasm?url";
import tsxWasmUrl from "tree-sitter-typescript/tree-sitter-tsx.wasm?url";
import typescriptTags from "tree-sitter-typescript/queries/tags.scm?raw";
import typescriptHighlights from "tree-sitter-typescript/queries/highlights.scm?raw";
import { fileName } from "@/lib/format";

/* Shared tree-sitter grammars (WASM) for outline and syntax
 * highlighting. Grammars load lazily on first use and stay
 * cached; queries compile once per language and kind. Python,
 * JavaScript, and TypeScript (including TSX/JSX) ship first;
 * other file types report no grammar instead of guessing. */

export type TreeSitterLanguage =
  | "python"
  | "javascript"
  | "typescript"
  | "tsx";

const EXTENSIONS: Record<string, TreeSitterLanguage> = {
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

interface Grammar {
  wasmUrl: string;
  tagsQuery: string;
  highlightsQuery: string;
}

const GRAMMARS: Record<TreeSitterLanguage, Grammar> = {
  python: {
    wasmUrl: pythonWasmUrl,
    tagsQuery: pythonTags,
    highlightsQuery: pythonHighlights,
  },
  javascript: {
    wasmUrl: javascriptWasmUrl,
    tagsQuery: `${javascriptTags}\n${JAVASCRIPT_CONSTANTS}`,
    highlightsQuery: javascriptHighlights,
  },
  typescript: {
    wasmUrl: typescriptWasmUrl,
    tagsQuery: `${javascriptTags}\n${typescriptTags}\n${JAVASCRIPT_CONSTANTS}`,
    highlightsQuery: `${javascriptHighlights}\n${typescriptHighlights}`,
  },
  tsx: {
    wasmUrl: tsxWasmUrl,
    tagsQuery: `${javascriptTags}\n${typescriptTags}\n${JAVASCRIPT_CONSTANTS}`,
    highlightsQuery: `${javascriptHighlights}\n${javascriptJsxHighlights}\n${typescriptHighlights}`,
  },
};

/** Tree-sitter language for a path, or null when no grammar ships. */
export function treeSitterLanguage(
  pathOrName: string | null | undefined,
): TreeSitterLanguage | null {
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
    globalThis as {
      process?: { cwd?: () => string; versions?: { node?: string } };
    }
  ).process;
  if (proc?.versions?.node && url.startsWith("/")) {
    return `${proc.cwd?.() ?? ""}${url}`;
  }
  return url;
}

let runtimeReady: Promise<void> | null = null;
const languages = new Map<TreeSitterLanguage, Promise<Language>>();
const queries = new Map<string, Promise<Query>>();

function loadLanguage(id: TreeSitterLanguage): Promise<Language> {
  let pending = languages.get(id);
  if (!pending) {
    pending = (async () => {
      runtimeReady ??= Parser.init({
        locateFile: () => resolveWasm(runtimeWasmUrl),
      });
      await runtimeReady;
      return Language.load(resolveWasm(GRAMMARS[id].wasmUrl));
    })();
    languages.set(id, pending);
  }
  return pending;
}

export type QueryKind = "tags" | "highlights";

/** Compiled upstream query for a language, cached. */
export function loadQuery(
  id: TreeSitterLanguage,
  kind: QueryKind,
): Promise<{ language: Language; query: Query }> {
  const key = `${id}:${kind}`;
  let pending = queries.get(key);
  if (!pending) {
    pending = loadLanguage(id).then((language) => {
      const grammar = GRAMMARS[id];
      const source =
        kind === "tags" ? grammar.tagsQuery : grammar.highlightsQuery;
      return new Query(language, source);
    });
    queries.set(key, pending);
  }
  return pending.then(async (query) => ({
    language: await loadLanguage(id),
    query,
  }));
}
