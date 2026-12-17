/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* In-memory backend for the browser preview. Same interface and
 * stats shape as the Tauri commands, documents addressed by id in
 * both; editing, undo, find, and tabs behave identically, only
 * durability differs, and the status bar says so. */

import { SETTINGS_TEMPLATE } from "@palim/settings";

import { FIND_LIMIT } from "./types";
import type {
  Backend,
  DirectoryEntry,
  DirectoryListing,
  DocumentSummary,
  EncodingMode,
  Match,
  ReplaceResult,
  SampleDoc,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
} from "./types";

export const SAMPLE_DOCS: SampleDoc[] = [
  {
    name: "welcome.md",
    path: "palim/welcome.md",
    text: [
      "# Palim",
      "",
      "Text that is never lost. Every edit is written to a",
      "write-ahead journal and synced before it applies, so",
      "unsaved work survives a crash and undo history outlives",
      "the process.",
      "",
      "## Try it",
      "",
      "- Click anywhere and type. The status bar tracks",
      "  unsaved state, encoding, and line ending; Layers",
      "  draws history as strata, one sheet per edit layer.",
      "- File, Edit, and View menus carry every command;",
      "  Ctrl+O opens a file, Ctrl+Shift+O a directory,",
      "  Ctrl+W closes a tab (dirty tabs ask first).",
      "- Ctrl+K opens the command palette: every action,",
      "  file, and heading in one place.",
      "- Esc enters Normal mode (hjkl, w, b, gg, G, v, x, u).",
      "  i returns to Insert. Typing works by default.",
      "  Key bindings are customizable in Settings (Ctrl+,),",
      "  backed by JSONC settings: ~/.palim/settings.json for",
      "  you, .palim/settings.json per workspace (it wins).",
      "",
      "## Design",
      "",
      "The document is a piece table over a memory-mapped",
      "original. Opening a huge file does not load it into",
      "RAM, and the webview only ever holds the visible",
      "window of lines.",
      "",
      "```rust",
      "let mut document = Document::open(path)?;",
      "document.insert(offset, \"hello\")?; // journaled first",
      "document.save()?;                   // atomic replace",
      "```",
      "",
      "## Status",
      "",
      "This preview runs the real frontend against an",
      "in-memory document. The desktop build swaps in the",
      "Rust core; nothing else changes.",
      "",
    ].join("\n"),
  },
  {
    name: "incident.sql",
    path: "palim/incident.sql",
    text: [
      "-- Incident window: error rate by service, last hour.",
      "SELECT service,",
      "       status,",
      "       count(*)              AS requests,",
      "       percentile_cont(0.95)",
      "         WITHIN GROUP (ORDER BY latency_ms) AS p95_ms",
      "FROM   access_log",
      "WHERE  ts >= now() - interval '1 hour'",
      "  AND  status >= 500",
      "GROUP  BY service, status",
      "ORDER  BY requests DESC",
      "LIMIT  50;",
      "",
      "-- Traces that crossed more than two services.",
      "SELECT trace_id, count(DISTINCT service) AS hops",
      "FROM   spans",
      "WHERE  started_at >= '2026-12-17 20:00:00+07'",
      "GROUP  BY trace_id",
      "HAVING count(DISTINCT service) > 2;",
      "",
    ].join("\n"),
  },
];

/* Settings in the preview: two virtual documents mirroring
 * ~/.palim/settings.json and <workspace>/.palim/settings.json,
 * persisted to localStorage so a reload keeps them. The seeded
 * texts show the JSONC shape; the desktop build reads real
 * files through the Rust core instead. */

export const USER_SETTINGS_PATH = "~/.palim/settings.json";

const WORKSPACE_SETTINGS_SEED = `{
    // Workspace settings: these override ~/.palim/settings.json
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

function workspaceSettingsPath(hint?: string): string {
  if (!hint) return "palim/.palim/settings.json";
  const normalized = hint.replace(/\\/g, "/");
  if (normalized.endsWith("/.palim/settings.json")) return normalized;
  const slash = normalized.lastIndexOf("/");
  const directory = slash === -1 ? "palim" : normalized.slice(0, slash);
  return `${directory}/.palim/settings.json`;
}

function settingsScopeOf(path: string): SettingsScope | null {
  const normalized = path.replace(/\\/g, "/");
  if (normalized === USER_SETTINGS_PATH) return "user";
  if (normalized.endsWith("/.palim/settings.json")) return "workspace";
  return null;
}

/** One open document in the preview, with its own undo history. */
export interface MemoryDocument extends DocumentSummary {
  lines: string[];
  undoStack: string[][];
  redoStack: string[][];
  encoding: string;
  detection: string;
  lineEnding: string;
}

export interface MemoryBackend extends Backend {
  kind: "memory";
  docs: MemoryDocument[];
}

export function createMemoryBackend(
  seedDocs: readonly SampleDoc[] = SAMPLE_DOCS,
): MemoryBackend {
  let nextId = 0;
  let untitledCounter = 0;
  const docs: MemoryDocument[] = seedDocs.map((seed) => ({
    id: ++nextId,
    name: seed.name,
    path: seed.path,
    lines: seed.text.split("\n"),
    undoStack: [],
    redoStack: [],
    dirty: false,
    encoding: "UTF-8",
    detection: "valid UTF-8",
    lineEnding: "LF",
  }));
  if (docs.length === 0) {
    throw new Error("createMemoryBackend needs at least one seed document");
  }

  const settingsText: Record<SettingsScope, string> = {
    user: storedSettings("user") ?? SETTINGS_TEMPLATE,
    workspace: storedSettings("workspace") ?? WORKSPACE_SETTINGS_SEED,
  };
  const settingsPath = (scope: SettingsScope, hint?: string): string =>
    scope === "user" ? USER_SETTINGS_PATH : workspaceSettingsPath(hint);
  const settingsFile = (scope: SettingsScope, hint?: string): SettingsFile => ({
    scope,
    path: settingsPath(scope, hint),
    text: settingsText[scope],
    exists: true,
  });
  const applySettingsText = (scope: SettingsScope, text: string): void => {
    settingsText[scope] = text;
    storeSettings(scope, text);
    const doc = docs.find(
      (entry) =>
        entry.path !== null &&
        (entry.path === settingsPath(scope) ||
          settingsScopeOf(entry.path) === scope),
    );
    if (doc) {
      doc.lines = text.split("\n");
      doc.dirty = false;
    }
  };

  /* Virtual workspace tree for the preview. The seeded documents
   * live under "palim/"; opening a directory replaces the tree
   * with the picked files, kept as File objects and read only
   * when opened, so picking a large directory reads nothing. */
  let workspaceRoot = "palim";
  const virtualFiles = new Map<string, File>();
  const knownPaths = (): string[] => {
    const paths = new Set<string>(virtualFiles.keys());
    if (workspaceRoot === "palim") {
      for (const doc of docs) if (doc.path) paths.add(doc.path);
      paths.add("palim/.palim/settings.json");
    }
    return [...paths];
  };
  const listDirectory = (path: string): DirectoryListing => {
    const prefix = path.endsWith("/") ? path : `${path}/`;
    const entries = new Map<string, DirectoryEntry>();
    for (const known of knownPaths()) {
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

  const stats = (doc: MemoryDocument): Stats => {
    /* Unsaved settings edits persist like a journal: reloading
     * the preview reapplies them, as journal recovery does on
     * the desktop. The dirty flag still tracks unsaved state. */
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
    return {
      id: doc.id,
      name: doc.name,
      path: doc.path,
      bytes: doc.lines.join("\n").length,
      lines: doc.lines.length,
      dirty: doc.dirty,
      recovered_transactions: 0,
      torn_tail: false,
      can_undo: doc.undoStack.length > 0,
      can_redo: doc.redoStack.length > 0,
      encoding: doc.encoding,
      detection: doc.detection,
      decode_errors: false,
      line_ending: doc.lineEnding,
    };
  };
  const snapshot = (doc: MemoryDocument): void => {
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
  ): MemoryDocument => {
    const doc: MemoryDocument = {
      id: ++nextId,
      name,
      path,
      lines: text.split("\n"),
      undoStack: [],
      redoStack: [],
      dirty: false,
      encoding: "UTF-8",
      detection: "valid UTF-8",
      lineEnding: "LF",
    };
    docs.push(doc);
    return doc;
  };

  const backend: MemoryBackend = {
    kind: "memory",
    docs,
    async open(path: string): Promise<Stats> {
      const existing = docs.find((entry) => entry.path === path);
      if (existing) return stats(existing);
      const scope = settingsScopeOf(path);
      const name = scope
        ? `settings.json (${scope === "user" ? "User" : "Workspace"})`
        : path.split(/[\\/]/).pop() || path;
      const virtual = virtualFiles.get(path);
      const text = scope
        ? settingsText[scope]
        : virtual
          ? (await virtual.text()).replace(/\r\n/g, "\n")
          : "";
      return stats(addDocument(name, path, text));
    },
    async newDocument(): Promise<Stats> {
      untitledCounter += 1;
      return stats(addDocument(`Untitled-${untitledCounter}`, null, ""));
    },
    async activate(id: number): Promise<Stats> {
      return stats(byId(id));
    },
    async listDocuments(): Promise<DocumentSummary[]> {
      return docs;
    },
    async close(id: number): Promise<DocumentSummary[]> {
      const index = docs.findIndex((entry) => entry.id === id);
      if (index !== -1) docs.splice(index, 1);
      return docs;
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
      snapshot(doc);
      const head = chars(doc, startLine).slice(0, startColumn).join("");
      const tail = chars(doc, endLine).slice(endColumn).join("");
      doc.lines.splice(startLine, endLine - startLine + 1, head + tail);
      return stats(doc);
    },
    async undo(id: number): Promise<Stats> {
      const doc = byId(id);
      const previous = doc.undoStack.pop();
      if (previous) {
        doc.redoStack.push(doc.lines.slice());
        doc.lines = previous;
        doc.dirty = true;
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
      }
      return stats(doc);
    },
    async save(id: number): Promise<Stats> {
      const doc = byId(id);
      if (doc.path === null) {
        throw new Error("document is untitled; save it under a path first");
      }
      doc.dirty = false;
      const scope = settingsScopeOf(doc.path);
      if (scope) {
        settingsText[scope] = doc.lines.join("\n");
        storeSettings(scope, settingsText[scope]);
      }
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
      doc.path = path;
      doc.name = path.split(/[\\/]/).pop() || path;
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
      /* The preview holds decoded text, so reopen and convert
       * differ only in the label the next save would use. */
      if (encoding !== doc.encoding) {
        doc.encoding = encoding;
        doc.detection = "chosen by user";
        if (mode === "convert") doc.dirty = true;
      }
      return stats(doc);
    },
    async setLineEnding(id: number, lineEnding: string): Promise<Stats> {
      const doc = byId(id);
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
      if (!query) return { stats: stats(doc), replaced: 0 };
      let replaced = 0;
      const next = doc.lines.map((line) => {
        const parts = line.split(query);
        replaced += parts.length - 1;
        return parts.join(replacement);
      });
      if (replaced > 0) {
        snapshot(doc);
        doc.lines = next;
      }
      return { stats: stats(doc), replaced };
    },
    async find(id: number, query: string): Promise<Match[]> {
      const doc = byId(id);
      const matches: Match[] = [];
      if (!query) return matches;
      doc.lines.forEach((text, line) => {
        let from = 0;
        for (;;) {
          const at = text.indexOf(query, from);
          if (at === -1 || matches.length >= FIND_LIMIT) break;
          matches.push({
            line,
            column: Array.from(text.slice(0, at)).length,
            offset: at,
          });
          from = at + Math.max(1, query.length);
        }
      });
      return matches;
    },
    pickOpenFile(): Promise<Stats | null> {
      /* The preview has no filesystem path to hand back, so the
       * picked file is read into a new in-memory document. */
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
            .text()
            .then((text) =>
              resolve(
                stats(
                  addDocument(
                    file.name,
                    `preview/${file.name}`,
                    text.replace(/\r\n/g, "\n"),
                  ),
                ),
              ),
            )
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
      return listDirectory(workspaceRoot);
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
      return listDirectory(path);
    },
    async loadSettings(workspaceHint?: string): Promise<SettingsFiles> {
      return {
        user: settingsFile("user", workspaceHint),
        workspace: settingsFile("workspace", workspaceHint),
      };
    },
    async writeSettings(
      scope: SettingsScope,
      text: string,
      workspaceHint?: string,
    ): Promise<SettingsFile> {
      applySettingsText(scope, text);
      return settingsFile(scope, workspaceHint);
    },
    async ensureSettings(
      scope: SettingsScope,
      workspaceHint?: string,
    ): Promise<SettingsFile> {
      if (!settingsText[scope]) {
        applySettingsText(
          scope,
          scope === "user" ? SETTINGS_TEMPLATE : WORKSPACE_SETTINGS_SEED,
        );
      }
      return settingsFile(scope, workspaceHint);
    },
  };
  return backend;
}
