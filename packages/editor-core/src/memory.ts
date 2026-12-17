/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* In-memory backend for the browser preview. Same interface and
 * stats shape as the Tauri commands; editing, undo, find, and
 * tabs behave identically, only durability differs, and the
 * status bar says so. */

import { FIND_LIMIT } from "./types";
import type {
  Backend,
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

const SETTINGS_TEMPLATE = `{
    // Palim settings (JSONC: comments and trailing commas allowed).
    // Workspace settings override user settings.
    "editor": {
        "tabSize": 4,
        "insertSpaces": true,
    },
    "keyBindings": [
        // { "command": "palette", "keys": "ctrl+k" },
    ],
}
`;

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
  dirty: boolean;
  encoding: string;
  detection: string;
  lineEnding: string;
}

export interface MemoryBackend extends Backend {
  kind: "memory";
  docs: MemoryDocument[];
  activate(name: string): Stats;
}

export function createMemoryBackend(
  seedDocs: readonly SampleDoc[] = SAMPLE_DOCS,
): MemoryBackend {
  const docs: MemoryDocument[] = seedDocs.map((seed) => ({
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
  const first = docs[0];
  if (first === undefined) {
    throw new Error("createMemoryBackend needs at least one seed document");
  }
  let active: MemoryDocument = first;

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
    const path = settingsPath(scope);
    const doc = docs.find(
      (entry) => entry.path === path || settingsScopeOf(entry.path) === scope,
    );
    if (doc) {
      doc.lines = text.split("\n");
      doc.dirty = false;
    }
  };

  const stats = (): Stats => {
    /* Unsaved settings edits persist like a journal: reloading
     * the preview reapplies them, as journal recovery does on
     * the desktop. The dirty flag still tracks unsaved state. */
    const scope = settingsScopeOf(active.path);
    if (scope) {
      settingsText[scope] = active.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
    return {
    path: active.path,
    bytes: active.lines.join("\n").length,
    lines: active.lines.length,
    dirty: active.dirty,
    recovered_transactions: 0,
    torn_tail: false,
    can_undo: active.undoStack.length > 0,
    can_redo: active.redoStack.length > 0,
    encoding: active.encoding,
    detection: active.detection,
    decode_errors: false,
    line_ending: active.lineEnding,
    };
  };
  const snapshot = (): void => {
    active.undoStack.push(active.lines.slice());
    if (active.undoStack.length > 200) active.undoStack.shift();
    active.redoStack.length = 0;
    active.dirty = true;
  };
  const chars = (line: number): string[] =>
    Array.from(active.lines[line] ?? "");

  return {
    kind: "memory",
    docs,
    activate(name: string): Stats {
      /* Path first: two settings documents share a file name. */
      const found =
        docs.find((doc) => doc.path === name) ??
        docs.find((doc) => doc.name === name);
      if (found) active = found;
      return stats();
    },
    async open(path: string): Promise<Stats> {
      const scope = settingsScopeOf(path);
      const name = scope
        ? `settings.json (${scope === "user" ? "User" : "Workspace"})`
        : path.split(/[\\/]/).pop() || path;
      let doc = docs.find((entry) => entry.path === path);
      if (!doc) {
        doc = {
          name,
          path,
          lines: scope ? settingsText[scope].split("\n") : [""],
          undoStack: [],
          redoStack: [],
          dirty: false,
          encoding: "UTF-8",
          detection: "valid UTF-8",
          lineEnding: "LF",
        };
        docs.push(doc);
      }
      active = doc;
      return stats();
    },
    async getLines(start: number, count: number): Promise<string[]> {
      return active.lines.slice(start, start + count);
    },
    async insert(line: number, column: number, text: string): Promise<Stats> {
      snapshot();
      const parts = text.split("\n");
      const current = chars(line);
      const before = current.slice(0, column).join("");
      const after = current.slice(column).join("");
      if (parts.length === 1) {
        active.lines[line] = before + text + after;
      } else {
        const replacement = parts.map((part, index) => {
          if (index === 0) return before + part;
          if (index === parts.length - 1) return part + after;
          return part;
        });
        active.lines.splice(line, 1, ...replacement);
      }
      return stats();
    },
    async deleteRange(
      startLine: number,
      startColumn: number,
      endLine: number,
      endColumn: number,
    ): Promise<Stats> {
      snapshot();
      const head = chars(startLine).slice(0, startColumn).join("");
      const tail = chars(endLine).slice(endColumn).join("");
      active.lines.splice(startLine, endLine - startLine + 1, head + tail);
      return stats();
    },
    async undo(): Promise<Stats> {
      const previous = active.undoStack.pop();
      if (previous) {
        active.redoStack.push(active.lines.slice());
        active.lines = previous;
        active.dirty = true;
      }
      return stats();
    },
    async redo(): Promise<Stats> {
      const next = active.redoStack.pop();
      if (next) {
        active.undoStack.push(active.lines.slice());
        active.lines = next;
        active.dirty = true;
      }
      return stats();
    },
    async save(): Promise<Stats> {
      active.dirty = false;
      const scope = settingsScopeOf(active.path);
      if (scope) {
        settingsText[scope] = active.lines.join("\n");
        storeSettings(scope, settingsText[scope]);
      }
      return stats();
    },
    async setEncoding(encoding: string, mode: EncodingMode): Promise<Stats> {
      /* The preview holds decoded text, so reopen and convert
       * differ only in the label the next save would use. */
      if (encoding !== active.encoding) {
        active.encoding = encoding;
        active.detection = "chosen by user";
        if (mode === "convert") active.dirty = true;
      }
      return stats();
    },
    async setLineEnding(lineEnding: string): Promise<Stats> {
      if (lineEnding !== active.lineEnding) {
        active.lineEnding = lineEnding;
        active.dirty = true;
      }
      return stats();
    },
    async replaceAll(query: string, replacement: string): Promise<ReplaceResult> {
      if (!query) return { stats: stats(), replaced: 0 };
      let replaced = 0;
      const next = active.lines.map((line) => {
        const parts = line.split(query);
        replaced += parts.length - 1;
        return parts.join(replacement);
      });
      if (replaced > 0) {
        snapshot();
        active.lines = next;
      }
      return { stats: stats(), replaced };
    },
    async find(query: string): Promise<Match[]> {
      const matches: Match[] = [];
      if (!query) return matches;
      active.lines.forEach((text, line) => {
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
}
