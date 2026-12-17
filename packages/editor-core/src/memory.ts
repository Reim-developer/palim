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
      "  Key bindings are customizable in Settings (Ctrl+,).",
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

  const stats = (): Stats => ({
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
  });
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
      const found = docs.find((doc) => doc.name === name);
      if (found) active = found;
      return stats();
    },
    async open(path: string): Promise<Stats> {
      const name = path.split(/[\\/]/).pop() || path;
      let doc = docs.find((entry) => entry.path === path);
      if (!doc) {
        doc = {
          name,
          path,
          lines: [""],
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
  };
}
