/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Query facet of the preview backend: find, folder search, and
 * the line filter over the document store and virtual tree. */

import ignore from "ignore";
import type { Ignore } from "ignore";

import { decodeBytes, detectEncodingInfo } from "./encoding";
import { searchEntries } from "./folder-search";
import type { FolderSearchEntry } from "./folder-search";
import { utf8Length, validateIndex } from "./memory-document";
import type { MemoryDocumentStore } from "./memory-document";
import { nameOf, parentOf } from "./memory-tree";
import type { MemoryTree } from "./memory-tree";
import { FIND_LIMIT } from "./types";
import type {
  DocumentBackend,
  FilteredLine,
  FindResult,
  FolderSearchOptions,
  FolderSearchResult,
  Match,
  TailPollResult,
} from "./types";

type MemoryQueryFacet = Pick<
  DocumentBackend,
  | "find"
  | "searchFolder"
  | "setFilter"
  | "getFilteredLines"
  | "rowOfLine"
  | "pollTail"
>;

export function createMemoryQueryFacet(deps: {
  documents: MemoryDocumentStore;
  tree: MemoryTree;
}): MemoryQueryFacet {
  const { documents, tree } = deps;
  const { docs, byId, assertText, stats } = documents;

  return {
    async find(id: number, query: string): Promise<FindResult> {
      const doc = byId(id);
      assertText(doc);
      const matches: Match[] = [];
      let total = 0;
      if (!query) return { matches, total };
      /* Offset is a document byte offset, as the Rust core
       * reports, not a line-local character index. */
      let lineStart = 0;
      doc.lines.forEach((text, line) => {
        let from = 0;
        for (;;) {
          const at = text.indexOf(query, from);
          if (at === -1) break;
          total += 1;
          if (matches.length < FIND_LIMIT) {
            matches.push({
            line,
            column: Array.from(text.slice(0, at)).length,
            offset:
              lineStart + utf8Length(text.slice(0, at)),
          });
          }
          from = at + Math.max(1, query.length);
        }
        lineStart += utf8Length(text) + 1;
      });
      return { matches, total };
    },
    async searchFolder(
      root: string,
      query: string,
      options: FolderSearchOptions,
    ): Promise<FolderSearchResult> {
      const empty: FolderSearchResult = {
        matches: [],
        total: 0,
        files: 0,
        truncated: false,
        skippedFiles: 0,
      };
      if (!query) return empty;
      const prefix = root === "" ? "" : `${root}/`;
      const known =
        root === tree.workspaceRoot() ||
        tree.hasDirectory(root) ||
        tree.filePaths().some((path) => path.startsWith(prefix)) ||
        docs.some((doc) => doc.path?.startsWith(prefix));
      if (!known) throw new Error(`${root} is not a directory`);
      /* Ignore files anywhere in the tree, matched with the
       * `ignore` package (gitignore semantics). The deepest
       * matcher that decides a path wins, as in git. */
      interface Matcher {
        dir: string;
        matcher: Ignore;
      }
      const matchers: Matcher[] = [];
      for (const [path, file] of tree.fileEntries()) {
        if (!path.startsWith(prefix)) continue;
        const name = nameOf(path);
        if (name !== ".gitignore" && name !== ".ignore") continue;
        if (typeof file.arrayBuffer !== "function") continue;
        const bytes = new Uint8Array(await file.arrayBuffer());
        const { encoding } = detectEncodingInfo(bytes);
        const { text } = decodeBytes(bytes, encoding);
        const dir = parentOf(path.slice(prefix.length));
        matchers.push({ dir, matcher: ignore().add(text) });
      }
      matchers.sort((a, b) => b.dir.length - a.dir.length);
      const isIgnored = (relativePath: string): boolean => {
        if (relativePath.split("/").includes(".git")) return true;
        if (relativePath.endsWith(".palim-journal")) return true;
        for (const { dir, matcher } of matchers) {
          const sub =
            dir === ""
              ? relativePath
              : relativePath.startsWith(`${dir}/`)
                ? relativePath.slice(dir.length + 1)
                : null;
          if (!sub) continue;
          const verdict = matcher.test(sub);
          if (verdict.ignored) return true;
          if (verdict.unignored) return false;
        }
        return false;
      };
      /* Open documents are searched from memory, dirty or not,
       * so unsaved edits are what results describe; their
       * virtual files are skipped. */
      const entries: FolderSearchEntry[] = [];
      const openPaths = new Set<string>();
      for (const doc of docs) {
        if (!doc.path?.startsWith(prefix) || doc.kind === "image") continue;
        /* Relative paths carry no root prefix, so membership
         * in an unnamed workspace is the virtual tree itself;
         * documents from elsewhere stay out of its search. */
        if (root === "" && !tree.hasFile(doc.path)) continue;
        openPaths.add(doc.path);
        const relativePath = doc.path.slice(prefix.length);
        if (isIgnored(relativePath)) continue;
        entries.push({
          path: doc.path,
          relativePath,
          text: doc.lines.join("\n"),
        });
      }
      let skippedFiles = 0;
      const candidates = tree.fileEntries()
        .filter(([path]) => path.startsWith(prefix) && !openPaths.has(path))
        .sort(([a], [b]) => a.localeCompare(b));
      for (const [path, file] of candidates) {
        const relativePath = path.slice(prefix.length);
        if (isIgnored(relativePath)) continue;
        if (typeof file.arrayBuffer !== "function") continue;
        if (file.size > 64 * 1024 * 1024) {
          skippedFiles += 1;
          continue;
        }
        const bytes = new Uint8Array(await file.arrayBuffer());
        const { encoding } = detectEncodingInfo(bytes);
        const wide =
          encoding.startsWith("UTF-16") || encoding.startsWith("UTF-32");
        if (!wide && bytes.subarray(0, 8192).includes(0)) continue;
        const { text } = decodeBytes(bytes, encoding);
        entries.push({ path, relativePath, text });
      }
      const result = searchEntries(entries, query, options);
      return { ...result, skippedFiles };
    },
    async setFilter(
      id: number,
      query: string | null,
    ): Promise<{ total: number }> {
      const doc = byId(id);
      assertText(doc);
      if (query === null || query === "") {
        doc.filter = null;
        return { total: doc.lines.length };
      }
      const matched: number[] = [];
      doc.lines.forEach((text, line) => {
        if (text.includes(query)) matched.push(line);
      });
      const lines = Uint32Array.from(matched);
      doc.filter = { query, lines };
      return { total: lines.length };
    },
    async getFilteredLines(
      id: number,
      startRow: number,
      count: number,
    ): Promise<FilteredLine[]> {
      validateIndex(startRow, "startRow");
      validateIndex(count, "count");
      const doc = byId(id);
      assertText(doc);
      if (!doc.filter) return [];
      return Array.from(
        doc.filter.lines.subarray(startRow, startRow + count),
        (line) => ({ line, text: doc.lines[line] ?? "" }),
      );
    },
    async rowOfLine(id: number, line: number): Promise<number | null> {
      validateIndex(line, "line");
      const doc = byId(id);
      assertText(doc);
      if (!doc.filter) return line;
      const lines = doc.filter.lines;
      let low = 0;
      let high = lines.length - 1;
      while (low <= high) {
        const mid = (low + high) >> 1;
        const value = lines[mid] ?? -1;
        if (value === line) return mid;
        if (value < line) low = mid + 1;
        else high = mid - 1;
      }
      return null;
    },
    async pollTail(id: number): Promise<TailPollResult> {
      assertText(byId(id));
      /* No file exists behind a preview document; following is
       * honestly unavailable, never simulated. */
      const doc = byId(id);
      return {
        outcome: "changed",
        stats: stats(doc),
        appendedLines: 0,
        filterTotal: doc.filter ? doc.filter.lines.length : null,
      };
    },
  };
}
