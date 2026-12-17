/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* In-memory backend for the browser preview. Same interface and
 * stats shape as the Tauri commands, documents addressed by id in
 * both. It starts empty, like the desktop: no seeded documents
 * and no workspace until the user opens one. Picked files are
 * decoded with the same detection the Rust core uses, encoding
 * conversion and reopen act on the real bytes, and saving
 * encodes with the chosen encoding and line ending, failing on
 * unmappable characters. Only durability differs, and the
 * status bar says so. */

import { SETTINGS_TEMPLATE } from "@palim/settings";

import {
  applyLineEnding,
  decodeBytes,
  detectEncodingInfo,
  detectLineEnding,
  encodeText,
} from "./encoding";
import { ENCODINGS, FIND_LIMIT } from "./types";
import type { Detection } from "./encoding";
import type {
  Backend,
  DirectoryEntry,
  DirectoryListing,
  DocumentSummary,
  Encoding,
  EncodingMode,
  LineEnding,
  FilteredLine,
  FindResult,
  Match,
  ReplaceResult,
  SeedDoc,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
  TailPollResult,
} from "./types";

/* Settings in the preview live in browser storage, not on a
 * filesystem; their paths say so. A scope that was never written
 * does not exist yet, exactly like a missing settings file on
 * the desktop. */

export const USER_SETTINGS_PATH = "preview://user/.palim/settings.json";
export const WORKSPACE_SETTINGS_PATH =
  "preview://workspace/.palim/settings.json";

const WORKSPACE_SETTINGS_SEED = `{
    // Workspace settings: these override user settings
    // for this project only.
    "keyBindings": [],
}
`;

const SETTINGS_STORAGE_KEYS: Record<SettingsScope, string> = {
  user: "palim.settings.user.v1",
  workspace: "palim.settings.workspace.v1",
};

function storedSettings(scope: SettingsScope): string | null {
  try {
    return window.localStorage.getItem(SETTINGS_STORAGE_KEYS[scope]);
  } catch {
    return null;
  }
}

function storeSettings(scope: SettingsScope, text: string): void {
  try {
    window.localStorage.setItem(SETTINGS_STORAGE_KEYS[scope], text);
  } catch {
    /* Storage unavailable: settings still apply this session. */
  }
}

function settingsScopeOf(path: string): SettingsScope | null {
  if (path === USER_SETTINGS_PATH) return "user";
  if (path === WORKSPACE_SETTINGS_PATH) return "workspace";
  return null;
}

/** One open document in the preview, with its own undo history. */
export interface MemoryDocument extends DocumentSummary {
  lines: string[];
  undoStack: string[][];
  redoStack: string[][];
  encoding: Encoding;
  detection: Detection;
  decodeErrors: boolean;
  lineEnding: LineEnding;
  /** Bytes as last opened or saved; reopen reinterprets these. */
  savedBytes: Uint8Array;
  /** Cached filter index: query plus matching line numbers. */
  filter: { query: string; lines: number[] } | null;
}

export interface MemoryBackend extends Backend {
  kind: "memory";
  docs: MemoryDocument[];
}

interface DocumentInit {
  encoding?: Encoding;
  detection?: Detection;
  decodeErrors?: boolean;
  lineEnding?: LineEnding;
  savedBytes?: Uint8Array;
}

export function createMemoryBackend(
  seedDocs: readonly SeedDoc[] = [],
): MemoryBackend {
  let nextId = 0;
  let untitledCounter = 0;
  const docs: MemoryDocument[] = [];

  const settingsText: Record<SettingsScope, string | null> = {
    user: storedSettings("user"),
    workspace: storedSettings("workspace"),
  };
  const settingsPath = (scope: SettingsScope): string =>
    scope === "user" ? USER_SETTINGS_PATH : WORKSPACE_SETTINGS_PATH;
  const settingsFile = (scope: SettingsScope): SettingsFile => ({
    scope,
    path: settingsPath(scope),
    text: settingsText[scope] ?? "",
    exists: settingsText[scope] !== null,
    recovered: false,
  });
  const applySettingsText = (scope: SettingsScope, text: string): void => {
    settingsText[scope] = text;
    storeSettings(scope, text);
    const doc = docs.find((entry) => entry.path === settingsPath(scope));
    if (doc) {
      doc.lines = text.split("\n");
      doc.filter = null;
      doc.savedBytes = encodeText(text, "UTF-8");
      doc.dirty = false;
    }
  };

  /* Picked directory tree. Files stay as File objects and are
   * read only when opened, so picking a large directory reads
   * nothing. No directory is open until the user picks one. */
  let workspaceRoot: string | null = null;
  const virtualFiles = new Map<string, File>();
  const listDirectory = (path: string): DirectoryListing => {
    const prefix = path.endsWith("/") ? path : `${path}/`;
    const entries = new Map<string, DirectoryEntry>();
    for (const known of virtualFiles.keys()) {
      if (!known.startsWith(prefix)) continue;
      const rest = known.slice(prefix.length);
      if (!rest) continue;
      const slash = rest.indexOf("/");
      const name = slash === -1 ? rest : rest.slice(0, slash);
      const entryPath = prefix + name;
      if (!entries.has(entryPath)) {
        entries.set(entryPath, {
          name,
          path: entryPath,
          isDirectory: slash !== -1,
          isSymlink: false,
        });
      }
    }
    const sorted = [...entries.values()].sort((a, b) =>
      a.isDirectory === b.isDirectory
        ? a.name.localeCompare(b.name)
        : a.isDirectory
          ? -1
          : 1,
    );
    return {
      path,
      name: path.split("/").filter(Boolean).pop() ?? path,
      entries: sorted.slice(0, 2000),
      truncated: sorted.length > 2000,
    };
  };

  const byId = (id: number): MemoryDocument => {
    const doc = docs.find((entry) => entry.id === id);
    if (!doc) throw new Error(`document ${id} is not open`);
    return doc;
  };

  /* Unsaved settings edits persist like a journal: reloading
   * the preview reapplies them, as journal recovery does on the
   * desktop. Persisting happens on edit, not on stats reads. */
  const persistSettings = (doc: MemoryDocument): void => {
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
  };

  const stats = (doc: MemoryDocument): Stats => {
    return {
      id: doc.id,
      name: doc.name,
      path: doc.path,
      bytes: encodeText(doc.lines.join("\n"), "UTF-8").length,
      lines: doc.lines.length,
      dirty: doc.dirty,
      journaled: false,
      recovered_transactions: 0,
      torn_tail: false,
      recovery_conflict: false,
      exists: doc.path !== null,
      undo_depth: doc.undoStack.length,
      redo_depth: doc.redoStack.length,
      encoding: doc.encoding,
      detection: doc.detection,
      decode_errors: doc.decodeErrors,
      line_ending: doc.lineEnding,
    };
  };
  const snapshot = (doc: MemoryDocument): void => {
    doc.filter = null;
    doc.undoStack.push(doc.lines.slice());
    if (doc.undoStack.length > 200) doc.undoStack.shift();
    doc.redoStack.length = 0;
    doc.dirty = true;
  };
  const chars = (doc: MemoryDocument, line: number): string[] =>
    Array.from(doc.lines[line] ?? "");

  const addDocument = (
    name: string,
    path: string | null,
    text: string,
    init: DocumentInit = {},
  ): MemoryDocument => {
    const lineEnding = init.lineEnding ?? detectLineEnding(text);
    const normalized = applyLineEnding(text, "LF");
    const doc: MemoryDocument = {
      id: ++nextId,
      name,
      path,
      lines: normalized.split("\n"),
      undoStack: [],
      redoStack: [],
      dirty: false,
      encoding: init.encoding ?? "UTF-8",
      detection: init.detection ?? "valid UTF-8",
      decodeErrors: init.decodeErrors ?? false,
      lineEnding,
      filter: null,
      savedBytes:
        init.savedBytes ??
        encodeText(
          applyLineEnding(normalized, lineEnding),
          init.encoding ?? "UTF-8",
        ),
    };
    docs.push(doc);
    return doc;
  };

  const addBytesDocument = (
    name: string,
    path: string,
    bytes: Uint8Array,
  ): MemoryDocument => {
    const { encoding, detection } = detectEncodingInfo(bytes);
    const { text, decodeErrors } = decodeBytes(bytes, encoding);
    return addDocument(name, path, text, {
      encoding,
      detection,
      decodeErrors,
      savedBytes: bytes,
    });
  };

  for (const seed of seedDocs) {
    addDocument(seed.name, seed.path, seed.text);
  }

  /* Encodes the document as it would be written; throws on
   * characters the encoding cannot represent. */
  const encodeDocument = (doc: MemoryDocument): Uint8Array =>
    encodeText(
      applyLineEnding(doc.lines.join("\n"), doc.lineEnding),
      doc.encoding,
    );

  const markSaved = (doc: MemoryDocument): void => {
    doc.savedBytes = encodeDocument(doc);
    doc.dirty = false;
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
  };

  const backend: MemoryBackend = {
    kind: "memory",
    docs,
    async open(path: string): Promise<Stats> {
      const existing = docs.find((entry) => entry.path === path);
      if (existing) return stats(existing);
      const scope = settingsScopeOf(path);
      if (scope) {
        return stats(
          addDocument(
            `settings.json (${scope === "user" ? "User" : "Workspace"})`,
            path,
            settingsText[scope] ?? "",
          ),
        );
      }
      const virtual = virtualFiles.get(path);
      if (!virtual) {
        throw new Error(`${path} is not available in the web preview`);
      }
      const bytes = new Uint8Array(await virtual.arrayBuffer());
      return stats(
        addBytesDocument(path.split(/[\\/]/).pop() || path, path, bytes),
      );
    },
    async newDocument(): Promise<Stats> {
      untitledCounter += 1;
      return stats(addDocument(`Untitled-${untitledCounter}`, null, ""));
    },
    async activate(id: number): Promise<Stats> {
      return stats(byId(id));
    },
    async listDocuments(): Promise<DocumentSummary[]> {
      return docs.map((doc) => ({
        id: doc.id,
        name: doc.name,
        path: doc.path,
        dirty: doc.dirty,
      }));
    },
    async close(id: number): Promise<DocumentSummary[]> {
      const index = docs.findIndex((entry) => entry.id === id);
      if (index !== -1) docs.splice(index, 1);
      return this.listDocuments();
    },
    async getLines(id: number, start: number, count: number): Promise<string[]> {
      return byId(id).lines.slice(start, start + count);
    },
    async insert(
      id: number,
      line: number,
      column: number,
      text: string,
    ): Promise<Stats> {
      const doc = byId(id);
      if (!text) return stats(doc);
      snapshot(doc);
      const parts = text.split("\n");
      const current = chars(doc, line);
      const before = current.slice(0, column).join("");
      const after = current.slice(column).join("");
      if (parts.length === 1) {
        doc.lines[line] = before + text + after;
      } else {
        const replacement = parts.map((part, index) => {
          if (index === 0) return before + part;
          if (index === parts.length - 1) return part + after;
          return part;
        });
        doc.lines.splice(line, 1, ...replacement);
      }
      persistSettings(doc);
      return stats(doc);
    },
    async deleteRange(
      id: number,
      startLine: number,
      startColumn: number,
      endLine: number,
      endColumn: number,
    ): Promise<Stats> {
      const doc = byId(id);
      if (startLine === endLine && startColumn === endColumn) {
        return stats(doc);
      }
      snapshot(doc);
      const head = chars(doc, startLine).slice(0, startColumn).join("");
      const tail = chars(doc, endLine).slice(endColumn).join("");
      doc.lines.splice(startLine, endLine - startLine + 1, head + tail);
      persistSettings(doc);
      return stats(doc);
    },
    async undo(id: number): Promise<Stats> {
      const doc = byId(id);
      const previous = doc.undoStack.pop();
      if (previous) {
        doc.redoStack.push(doc.lines.slice());
        doc.lines = previous;
        doc.dirty = true;
        persistSettings(doc);
      }
      return stats(doc);
    },
    async redo(id: number): Promise<Stats> {
      const doc = byId(id);
      const next = doc.redoStack.pop();
      if (next) {
        doc.undoStack.push(doc.lines.slice());
        doc.lines = next;
        doc.dirty = true;
        persistSettings(doc);
      }
      return stats(doc);
    },
    async save(id: number): Promise<Stats> {
      const doc = byId(id);
      if (doc.path === null) {
        throw new Error("document is untitled; save it under a path first");
      }
      markSaved(doc);
      return stats(doc);
    },
    async saveAs(id: number, path: string): Promise<Stats> {
      const doc = byId(id);
      const owner = docs.find(
        (entry) => entry.id !== id && entry.path === path,
      );
      if (owner) {
        throw new Error(`${path} is already open in another tab`);
      }
      /* Encode before rebinding, so an unmappable character
       * fails without moving the document. */
      const savedBytes = encodeDocument(doc);
      doc.path = path;
      doc.name = path.split(/[\\/]/).pop() || path;
      doc.savedBytes = savedBytes;
      doc.dirty = false;
      const scope = settingsScopeOf(path);
      if (scope) {
        settingsText[scope] = doc.lines.join("\n");
        storeSettings(scope, settingsText[scope]);
      }
      return stats(doc);
    },
    async setEncoding(
      id: number,
      encoding: string,
      mode: EncodingMode,
    ): Promise<Stats> {
      const doc = byId(id);
      if (!(ENCODINGS as readonly string[]).includes(encoding)) {
        throw new Error(`unsupported encoding ${encoding}`);
      }
      const target = encoding as Encoding;
      if (mode === "reopen") {
        /* Reinterpret the bytes as last opened or saved,
         * discarding unsaved edits, as the desktop does. */
        const { text, decodeErrors } = decodeBytes(doc.savedBytes, target);
        doc.encoding = target;
        doc.detection = "chosen by user";
        doc.decodeErrors = decodeErrors;
        doc.lineEnding = detectLineEnding(text);
        doc.lines = applyLineEnding(text, "LF").split("\n");
        doc.undoStack = [];
        doc.redoStack = [];
        doc.dirty = false;
      } else if (target !== doc.encoding) {
        doc.encoding = target;
        doc.detection = "chosen by user";
        doc.dirty = true;
      }
      return stats(doc);
    },
    async setLineEnding(id: number, lineEnding: string): Promise<Stats> {
      const doc = byId(id);
      if (lineEnding !== "LF" && lineEnding !== "CRLF") {
        throw new Error(`unsupported line ending ${lineEnding}`);
      }
      if (lineEnding !== doc.lineEnding) {
        doc.lineEnding = lineEnding;
        doc.dirty = true;
      }
      return stats(doc);
    },
    async replaceAll(
      id: number,
      query: string,
      replacement: string,
    ): Promise<ReplaceResult> {
      const doc = byId(id);
      if (!query || query === replacement) {
        return { stats: stats(doc), replaced: 0 };
      }
      let replaced = 0;
      const next = doc.lines.map((line) => {
        const parts = line.split(query);
        replaced += parts.length - 1;
        return parts.join(replacement);
      });
      if (replaced > 0) {
        snapshot(doc);
        doc.lines = next;
        persistSettings(doc);
      }
      return { stats: stats(doc), replaced };
    },
    async find(id: number, query: string): Promise<FindResult> {
      const doc = byId(id);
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
              lineStart + encodeText(text.slice(0, at), "UTF-8").length,
          });
          }
          from = at + Math.max(1, query.length);
        }
        lineStart += encodeText(text, "UTF-8").length + 1;
      });
      return { matches, total };
    },
    async setFilter(
      id: number,
      query: string | null,
    ): Promise<{ total: number }> {
      const doc = byId(id);
      if (query === null || query === "") {
        doc.filter = null;
        return { total: doc.lines.length };
      }
      const lines: number[] = [];
      doc.lines.forEach((text, line) => {
        if (text.includes(query)) lines.push(line);
      });
      doc.filter = { query, lines };
      return { total: lines.length };
    },
    async getFilteredLines(
      id: number,
      startRow: number,
      count: number,
    ): Promise<FilteredLine[]> {
      const doc = byId(id);
      if (!doc.filter) return [];
      return doc.filter.lines
        .slice(startRow, startRow + count)
        .map((line) => ({ line, text: doc.lines[line] ?? "" }));
    },
    async rowOfLine(id: number, line: number): Promise<number | null> {
      const doc = byId(id);
      if (!doc.filter) return line;
      const at = doc.filter.lines.indexOf(line);
      return at === -1 ? null : at;
    },
    async pollTail(id: number): Promise<TailPollResult> {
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
    pickOpenFile(): Promise<Stats | null> {
      /* The preview has no filesystem path to hand back, so the
       * picked file is read into a new in-memory document under
       * an explicit preview path. */
      return new Promise((resolve) => {
        const input = document.createElement("input");
        input.type = "file";
        input.onchange = () => {
          const file = input.files?.[0];
          if (!file) {
            resolve(null);
            return;
          }
          void file
            .arrayBuffer()
            .then((buffer) => {
              /* Same-name picks get distinct preview paths, so
               * tabs never alias each other. */
              let path = `preview/${file.name}`;
              for (
                let n = 2;
                docs.some((entry) => entry.path === path);
                n += 1
              ) {
                path = `preview/${n}/${file.name}`;
              }
              resolve(
                stats(
                  addBytesDocument(file.name, path, new Uint8Array(buffer)),
                ),
              );
            })
            .catch(() => resolve(null));
        };
        input.oncancel = () => resolve(null);
        input.click();
      });
    },
    async pickSaveFile(): Promise<string | null> {
      return null;
    },
    async workspace(): Promise<DirectoryListing | null> {
      return workspaceRoot === null ? null : listDirectory(workspaceRoot);
    },
    pickOpenDirectory(): Promise<DirectoryListing | null> {
      return new Promise((resolve) => {
        const input = document.createElement("input");
        input.type = "file";
        input.setAttribute("webkitdirectory", "");
        input.onchange = () => {
          const files = Array.from(input.files ?? []);
          const first = files[0];
          if (!first) {
            resolve(null);
            return;
          }
          virtualFiles.clear();
          for (const file of files) {
            virtualFiles.set(file.webkitRelativePath || file.name, file);
          }
          workspaceRoot =
            (first.webkitRelativePath || first.name).split("/")[0] ??
            "workspace";
          resolve(listDirectory(workspaceRoot));
        };
        input.oncancel = () => resolve(null);
        input.click();
      });
    },
    async listDirectory(path: string): Promise<DirectoryListing> {
      const known =
        path === workspaceRoot ||
        [...virtualFiles.keys()].some((known) =>
          known.startsWith(`${path}/`),
        );
      if (!known) {
        throw new Error(`${path} is not available in the web preview`);
      }
      return listDirectory(path);
    },
    async loadSettings(): Promise<SettingsFiles> {
      return {
        user: settingsFile("user"),
        workspace: settingsFile("workspace"),
      };
    },
    async writeSettings(
      scope: SettingsScope,
      text: string,
    ): Promise<SettingsFile> {
      if (docs.some((entry) => entry.path === settingsPath(scope))) {
        throw new Error(
          "settings document is open; edit it in the editor",
        );
      }
      applySettingsText(scope, text);
      return settingsFile(scope);
    },
    async ensureSettings(scope: SettingsScope): Promise<SettingsFile> {
      if (settingsText[scope] === null) {
        applySettingsText(
          scope,
          scope === "user" ? SETTINGS_TEMPLATE : WORKSPACE_SETTINGS_SEED,
        );
      }
      return settingsFile(scope);
    },
  };
  return backend;
}
