/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { FIND_LIMIT } from "@palim/editor-core";
import type { Backend, Match, Stats } from "@palim/editor-core";
import { isSettingsPath } from "@palim/settings";
import type { Diagnostic } from "@palim/settings";
import { SAMPLE_DOC_ENTRIES, backend, normalizeStats } from "@/lib/backend";
import type { DocEntry, StatsView } from "@/lib/backend";
import {
  charLength,
  clamp,
  extractOutline,
  fileName,
  selectionRange,
} from "@/lib/format";
import type { OutlineEntry, Pos, SelectionRange } from "@/lib/format";

/* Editor state and every operation on it.
 *
 * Components render this state and call these methods; they hold
 * no document logic. Backend operations are serialized through one
 * queue: each keystroke awaits the backend, and two handlers
 * racing on the same cursor would insert out of order. The webview
 * only ever holds the visible window of lines (`lines` at
 * `topLine`). */

export type PanelId = "files" | "find" | "layers" | "settings";
export type Mode = "insert" | "normal";
export type EncodingMenuFocus = "encoding" | "eol";

export interface FindResult {
  line: number;
  column: number;
  text: string;
}

type RefreshMode = "cursor" | "scroll" | "recenter";

/** Notified after document operations. `text` carries the full
 * document only for settings files, which are small; other
 * documents report null so the webview never holds them whole. */
export type DocumentListener = (path: string, text: string | null) => void;

const FIND_RESULT_LIMIT = 200;

export class EditorStore {
  stats = $state<StatsView | null>(null);
  docs = $state<DocEntry[]>([]);
  topLine = $state(0);
  cursor = $state<Pos>({ line: 0, column: 0 });
  anchor = $state<Pos | null>(null);
  selecting = $state(false);
  lines = $state<string[]>([]);
  changedLines = $state<number[]>([]);
  matches = $state<Match[]>([]);
  matchQuery = $state("");
  findSummary = $state("");
  findResults = $state<FindResult[]>([]);
  panel = $state<PanelId>("files");
  leftOpen = $state(true);
  rightOpen = $state(false);
  focusMode = $state(false);
  paletteOpen = $state(false);
  encodingMenu = $state<EncodingMenuFocus | null>(null);
  message = $state("");
  outline = $state<OutlineEntry[]>([]);
  /** Schema/syntax diagnostics for the active settings document. */
  diagnostics = $state<Diagnostic[]>([]);
  mode = $state<Mode>("insert");
  /** Pending leader/sequence prefix, shown once in the status bar. */
  pendingKeys = $state("");
  viewportLines = $state(40);

  selection: SelectionRange | null = $derived(
    selectionRange(this.anchor, this.cursor),
  );

  readonly backendKind: "tauri" | "memory";
  #backend: Backend;
  #queue: Promise<void> = Promise.resolve();
  #booted = false;
  #listeners = new Set<DocumentListener>();

  constructor() {
    this.#backend = backend;
    this.backendKind = this.#backend.kind;
  }

  addDocumentListener(listener: DocumentListener): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /* ------------------------------------------------------------ */
  /* Plumbing                                                      */
  /* ------------------------------------------------------------ */

  #enqueue(operation: () => Promise<void>): Promise<void> {
    const run = async (): Promise<void> => {
      try {
        await operation();
      } catch (error) {
        this.message = String(error);
      }
    };
    this.#queue = this.#queue.then(run, run);
    return this.#queue;
  }

  #docsFromBackend(stats: StatsView | null): DocEntry[] {
    const docs = this.#backend.docs ?? [];
    if (docs.length > 0) return docs.map((doc) => ({ ...doc }));
    return stats ? [{ name: fileName(stats.path), path: stats.path }] : [];
  }

  async #refresh(mode: RefreshMode = "cursor"): Promise<void> {
    if (!this.stats) {
      this.lines = [];
      return;
    }
    const count = Math.max(1, this.viewportLines);
    let topLine = this.topLine;
    if (mode === "recenter") {
      topLine = this.cursor.line - Math.floor(count / 3);
    } else if (mode === "cursor") {
      if (this.cursor.line < topLine) topLine = this.cursor.line;
      if (this.cursor.line >= topLine + count) {
        topLine = this.cursor.line - count + 1;
      }
    }
    topLine = clamp(topLine, 0, Math.max(0, this.stats.lines - 1));
    const lines = await this.#backend.getLines(topLine, count);
    const cursorLine = clamp(this.cursor.line, 0, this.stats.lines - 1);
    const cursorText = lines[cursorLine - topLine];
    this.topLine = topLine;
    this.lines = lines;
    this.cursor = {
      line: cursorLine,
      column:
        cursorText === undefined
          ? this.cursor.column
          : clamp(this.cursor.column, 0, charLength(cursorText)),
    };
  }

  async #refreshOutline(stats: StatsView): Promise<void> {
    const head = await this.#backend.getLines(0, Math.min(1000, stats.lines));
    this.outline = extractOutline(head);
  }

  async #applyStats(
    raw: Stats,
    options: { outline?: boolean } = {},
  ): Promise<void> {
    const stats = normalizeStats(raw);
    this.stats = stats;
    this.docs = this.#docsFromBackend(stats);
    if (options.outline) await this.#refreshOutline(stats);
    await this.#refresh();
    if (this.#listeners.size > 0) {
      const text = isSettingsPath(stats.path)
        ? (await this.#backend.getLines(0, stats.lines)).join("\n")
        : null;
      for (const listener of this.#listeners) listener(stats.path, text);
    }
  }

  #resetDocumentView(): void {
    this.cursor = { line: 0, column: 0 };
    this.anchor = null;
    this.selecting = false;
    this.topLine = 0;
    this.changedLines = [];
    this.matches = [];
    this.matchQuery = "";
    this.findSummary = "";
    this.findResults = [];
    this.diagnostics = [];
  }

  #markChanged(line: number): void {
    if (!this.changedLines.includes(line)) this.changedLines.push(line);
  }

  /* Boot: the memory backend opens the welcome sample; under Tauri
   * no document is open until the user opens one (welcome sheet). */
  boot(): Promise<void> {
    if (this.#booted) return Promise.resolve();
    this.#booted = true;
    return this.#enqueue(async () => {
      this.docs = this.#docsFromBackend(null);
      if (this.#backend.kind === "memory" && this.#backend.activate) {
        const first = this.#backend.docs?.[0] ?? SAMPLE_DOC_ENTRIES[0];
        if (first) {
          await this.#applyStats(this.#backend.activate(first.name), {
            outline: true,
          });
          return;
        }
      }
      await this.#refresh();
    });
  }

  /* ------------------------------------------------------------ */
  /* Chrome state                                                  */
  /* ------------------------------------------------------------ */

  notify(message: string): void {
    this.message = message;
  }

  setViewportLines(count: number): void {
    if (count > 0 && count !== this.viewportLines) {
      this.viewportLines = count;
      void this.#enqueue(() => this.#refresh("scroll"));
    }
  }

  showPanel(panel: PanelId): void {
    this.panel = panel;
    this.leftOpen = true;
    void this.#enqueue(() => this.#refresh());
  }

  togglePanel(panel: PanelId): void {
    if (this.leftOpen && this.panel === panel) {
      this.leftOpen = false;
      void this.#enqueue(() => this.#refresh());
    } else {
      this.showPanel(panel);
    }
  }

  hideLeftPanel(): void {
    this.leftOpen = false;
    void this.#enqueue(() => this.#refresh());
  }

  setRightOpen(open: boolean): void {
    this.rightOpen = open;
    void this.#enqueue(() => this.#refresh());
  }

  toggleOutline(): void {
    this.setRightOpen(!this.rightOpen);
  }

  toggleFocusMode(): void {
    this.focusMode = !this.focusMode;
    void this.#enqueue(() => this.#refresh());
  }

  setMode(mode: Mode): void {
    this.mode = mode;
    this.pendingKeys = "";
    if (mode === "insert") this.selecting = false;
  }

  /* ------------------------------------------------------------ */
  /* Documents                                                     */
  /* ------------------------------------------------------------ */

  openPath(path: string): Promise<void> {
    return this.#enqueue(async () => {
      this.#resetDocumentView();
      const stats = await this.#backend.open(path);
      this.message = "";
      await this.#applyStats(stats, { outline: true });
    });
  }

  activateTab(path: string): Promise<void> {
    return this.#enqueue(async () => {
      if (this.#backend.kind !== "memory" || !this.#backend.activate) return;
      if (this.stats && this.stats.path === path) return;
      this.#resetDocumentView();
      await this.#applyStats(this.#backend.activate(path), { outline: true });
    });
  }

  closeDocument(path: string): Promise<void> {
    return this.#enqueue(async () => {
      const docs = this.#backend.docs;
      if (this.#backend.kind !== "memory" || !docs || !this.#backend.activate) {
        this.#clearDocument();
        return;
      }
      const wasActive = Boolean(this.stats && this.stats.path === path);
      const index = docs.findIndex((doc) => doc.path === path);
      if (index !== -1) docs.splice(index, 1);
      if (docs.length === 0) {
        this.#clearDocument();
        return;
      }
      if (wasActive && docs[0]) {
        this.#resetDocumentView();
        await this.#applyStats(this.#backend.activate(docs[0].path), {
          outline: true,
        });
      } else {
        this.docs = this.#docsFromBackend(this.stats);
      }
    });
  }

  #clearDocument(): void {
    this.stats = null;
    this.diagnostics = [];
    this.lines = [];
    this.docs = [];
    this.outline = [];
    this.anchor = null;
    this.selecting = false;
  }

  save(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const stats = await this.#backend.save();
      this.changedLines = [];
      this.message = "";
      await this.#applyStats(stats);
    });
  }

  /** Replaces the whole document as one visible change. Used by
   * the Settings UI when the settings document is open, so the
   * edit goes through the journal like any other. */
  replaceWholeText(text: string): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const lastLine = this.stats.lines - 1;
      const tail = await this.#backend.getLines(lastLine, 1);
      const deleted = await this.#backend.deleteRange(
        0,
        0,
        lastLine,
        charLength(tail[0] ?? ""),
      );
      const stats = text
        ? await this.#backend.insert(0, 0, text)
        : deleted;
      await this.#applyStats(stats, { outline: true });
    });
  }

  undo(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      this.anchor = null;
      this.selecting = false;
      await this.#applyStats(await this.#backend.undo());
    });
  }

  redo(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      this.anchor = null;
      this.selecting = false;
      await this.#applyStats(await this.#backend.redo());
    });
  }

  /* ------------------------------------------------------------ */
  /* Editing                                                       */
  /* ------------------------------------------------------------ */

  async #deleteSelection(): Promise<boolean> {
    const sel = this.selection;
    if (!sel) return false;
    const stats = await this.#backend.deleteRange(
      sel.start.line,
      sel.start.column,
      sel.end.line,
      sel.end.column,
    );
    this.cursor = { ...sel.start };
    this.anchor = null;
    this.selecting = false;
    await this.#applyStats(stats);
    return true;
  }

  insertText(text: string): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const sel = this.selection;
      if (sel) {
        await this.#backend.deleteRange(
          sel.start.line,
          sel.start.column,
          sel.end.line,
          sel.end.column,
        );
        this.cursor = { ...sel.start };
        this.anchor = null;
        this.selecting = false;
      }
      const { line, column } = this.cursor;
      const stats = await this.#backend.insert(line, column, text);
      this.#markChanged(line);
      const parts = text.split("\n");
      const last = parts[parts.length - 1] ?? "";
      this.cursor =
        parts.length > 1
          ? { line: line + parts.length - 1, column: charLength(last) }
          : { line, column: column + charLength(text) };
      await this.#applyStats(stats);
    });
  }

  backspace(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      if (await this.#deleteSelection()) return;
      const { line, column } = this.cursor;
      if (column > 0) {
        const stats = await this.#backend.deleteRange(
          line,
          column - 1,
          line,
          column,
        );
        this.cursor = { line, column: column - 1 };
        this.#markChanged(line);
        await this.#applyStats(stats);
      } else if (line > 0) {
        const previous = await this.#backend.getLines(line - 1, 1);
        const previousLength = charLength(previous[0] ?? "");
        const stats = await this.#backend.deleteRange(
          line - 1,
          previousLength,
          line,
          0,
        );
        this.cursor = { line: line - 1, column: previousLength };
        await this.#applyStats(stats);
      }
    });
  }

  deleteChar(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      if (await this.#deleteSelection()) return;
      const { line, column } = this.cursor;
      const current = this.lines[line - this.topLine] ?? "";
      if (column < charLength(current)) {
        const stats = await this.#backend.deleteRange(
          line,
          column,
          line,
          column + 1,
        );
        this.#markChanged(line);
        await this.#applyStats(stats);
      } else if (line + 1 < this.stats.lines) {
        const stats = await this.#backend.deleteRange(line, column, line + 1, 0);
        await this.#applyStats(stats);
      }
    });
  }

  moveCursor(line: number, column: number, extend: boolean): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      this.anchor = extend ? (this.anchor ?? { ...this.cursor }) : null;
      this.cursor = {
        line: clamp(line, 0, this.stats.lines - 1),
        column: Math.max(0, column),
      };
      await this.#refresh();
    });
  }

  goTo(line: number, column: number): Promise<void> {
    return this.#enqueue(async () => {
      this.cursor = { line, column };
      this.anchor = null;
      this.selecting = false;
      await this.#refresh("recenter");
    });
  }

  wordMove(direction: 1 | -1): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const lines = await this.#backend.getLines(0, this.stats.lines);
      const flat: { line: number; column: number; ch: string }[] = [];
      lines.forEach((text, line) => {
        Array.from(text).forEach((ch, column) =>
          flat.push({ line, column, ch }),
        );
        flat.push({ line, column: charLength(text), ch: "\n" });
      });
      let index = flat.findIndex(
        (entry) =>
          entry.line === this.cursor.line &&
          entry.column === this.cursor.column,
      );
      if (index === -1) index = flat.length - 1;
      const isWord = (ch: string): boolean => /[\p{L}\p{N}_]/u.test(ch);
      if (direction > 0) {
        while (index < flat.length - 1 && isWord(flat[index]?.ch ?? "")) {
          index += 1;
        }
        while (index < flat.length - 1 && !isWord(flat[index]?.ch ?? "")) {
          index += 1;
        }
      } else {
        index = Math.max(0, index - 1);
        while (index > 0 && !isWord(flat[index]?.ch ?? "")) index -= 1;
        while (index > 0 && isWord(flat[index - 1]?.ch ?? "")) index -= 1;
      }
      const target = flat[index] ?? { line: 0, column: 0 };
      this.anchor = this.selecting
        ? (this.anchor ?? { ...this.cursor })
        : null;
      this.cursor = { line: target.line, column: target.column };
      await this.#refresh();
    });
  }

  toggleSelect(): void {
    if (this.selecting) {
      this.selecting = false;
      this.anchor = null;
    } else {
      this.selecting = true;
      this.anchor = { ...this.cursor };
    }
  }

  clearSelection(): void {
    this.selecting = false;
    this.anchor = null;
  }

  selectAll(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const last = await this.#backend.getLines(this.stats.lines - 1, 1);
      this.anchor = { line: 0, column: 0 };
      this.cursor = {
        line: this.stats.lines - 1,
        column: charLength(last[0] ?? ""),
      };
      await this.#refresh();
    });
  }

  async #selectedText(): Promise<string> {
    const sel = this.selection;
    if (!sel) return "";
    const lines = await this.#backend.getLines(
      sel.start.line,
      sel.end.line - sel.start.line + 1,
    );
    if (lines.length === 1) {
      return Array.from(lines[0] ?? "")
        .slice(sel.start.column, sel.end.column)
        .join("");
    }
    const head = Array.from(lines[0] ?? "").slice(sel.start.column).join("");
    const tail = Array.from(lines[lines.length - 1] ?? "")
      .slice(0, sel.end.column)
      .join("");
    return [head, ...lines.slice(1, -1), tail].join("\n");
  }

  copySelection(): Promise<void> {
    return this.#enqueue(async () => {
      const text = await this.#selectedText();
      if (text && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
      }
    });
  }

  cutSelection(): Promise<void> {
    return this.#enqueue(async () => {
      const text = await this.#selectedText();
      if (text && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
      }
      if (text) await this.#deleteSelection();
    });
  }

  paste(): Promise<void> {
    return this.#enqueue(async () => {
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText();
        if (text) {
          /* insertText enqueues behind this operation. */
          void this.insertText(text.replace(/\r\n/g, "\n"));
        }
      }
    });
  }

  /* ------------------------------------------------------------ */
  /* Mouse and scrolling                                           */
  /* ------------------------------------------------------------ */

  mouseDown(pos: Pos, extend: boolean): Promise<void> {
    return this.#enqueue(async () => {
      this.anchor = extend && this.anchor ? this.anchor : { ...pos };
      this.cursor = pos;
      await this.#refresh();
    });
  }

  mouseDrag(pos: Pos): Promise<void> {
    return this.#enqueue(async () => {
      this.cursor = pos;
      await this.#refresh();
    });
  }

  mouseUp(): void {
    if (this.anchor && !this.selection) this.anchor = null;
  }

  scrollBy(deltaLines: number): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      this.topLine = clamp(this.topLine + deltaLines, 0, this.stats.lines - 1);
      await this.#refresh("scroll");
    });
  }

  scrollTo(topLine: number): Promise<void> {
    return this.#enqueue(async () => {
      this.topLine = topLine;
      await this.#refresh("scroll");
    });
  }

  /* ------------------------------------------------------------ */
  /* Find, replace, encoding                                       */
  /* ------------------------------------------------------------ */

  runFind(query: string): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats || !query) {
        this.matches = [];
        this.matchQuery = query;
        this.findResults = [];
        this.findSummary = "Type and press Enter.";
        return;
      }
      const matches = await this.#backend.find(query);
      const previews = new Map<number, string>();
      const results: FindResult[] = [];
      for (const match of matches.slice(0, FIND_RESULT_LIMIT)) {
        if (!previews.has(match.line)) {
          const lines = await this.#backend.getLines(match.line, 1);
          previews.set(match.line, lines[0] ?? "");
        }
        results.push({
          line: match.line,
          column: match.column,
          text: previews.get(match.line) ?? "",
        });
      }
      this.matches = matches;
      this.matchQuery = query;
      this.findResults = results;
      this.findSummary =
        matches.length >= FIND_LIMIT
          ? `${FIND_LIMIT}+ matches (truncated)`
          : `${matches.length} match${matches.length === 1 ? "" : "es"}`;
    });
  }

  replaceAll(query: string, replacement: string): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats || !query) return;
      const result = await this.#backend.replaceAll(query, replacement);
      await this.#applyStats(result.stats);
      this.message =
        result.replaced === 0
          ? "No matches to replace"
          : `Replaced ${result.replaced} occurrence${result.replaced === 1 ? "" : "s"} (one undo step)`;
      /* Refresh matches behind this operation. */
      void this.runFind(query);
    });
  }

  applyEncoding(
    encoding: string,
    mode: "convert" | "reopen",
  ): Promise<void> {
    return this.#enqueue(async () => {
      this.encodingMenu = null;
      if (mode === "reopen" && this.stats?.dirty) {
        const proceed = window.confirm(
          "Reopen with a different encoding discards unsaved edits. Continue?",
        );
        if (!proceed) return;
      }
      await this.#applyStats(await this.#backend.setEncoding(encoding, mode));
    });
  }

  applyLineEnding(lineEnding: string): Promise<void> {
    return this.#enqueue(async () => {
      this.encodingMenu = null;
      await this.#applyStats(await this.#backend.setLineEnding(lineEnding));
    });
  }
}

export const editor = new EditorStore();
