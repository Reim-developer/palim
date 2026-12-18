/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { Backend, ImageData, Stats } from "@palim/editor-core";
import { isSettingsPath } from "@palim/settings";
import { backend, normalizeStats } from "@/lib/backend";
import type { DocEntry, StatsView } from "@/lib/backend";
import {
  charLength,
  clamp,
  MAX_WINDOW_LINES,
  windowLines,
} from "@/lib/format";
import type { OutlineEntry } from "@/lib/format";
import { ListenerSet, SerialQueue } from "@/lib/observable";
import { extractOutline } from "@/lib/outline";
import { treeSitterLanguage } from "@/lib/treesitter";
import type { EditorChrome } from "@/state/editor-chrome.svelte";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import { NotificationCenter } from "@/state/notifications.svelte";
import type { Notification } from "@/state/notifications.svelte";
import type { PaneView } from "@/state/pane.svelte";

export type RefreshMode = "cursor" | "scroll" | "recenter";

/** Notified after document operations. `text` carries the full
 * document only for settings files, which are small; other
 * documents report null so the webview never holds them whole. */
export type DocumentListener = (path: string, text: string | null) => void;

/** Notified when the user opens a workspace directory. Settings
 * reloads workspace scope from the new root. */
export type WorkspaceListener = (path: string) => void;

const OUTLINE_LINE_LIMIT = 10000;

/* The shared session under every editor controller: the backend,
 * the serial operation queue, the open-document list, the line
 * window refresh, outline, status messages, and listeners.
 *
 * Backend operations are serialized through one queue: each
 * keystroke awaits the backend, and two handlers racing on the
 * same cursor would insert out of order. Controllers act on the
 * focused group's pane through this session; methods named
 * *Locked run with the queue already held and must not enqueue.
 * The three lazy dependencies break construction cycles: groups,
 * chrome, and search are built after the session and read it
 * directly. */
interface EditorSessionDeps {
  groups: () => EditorGroups;
  chrome: () => EditorChrome;
  search: () => EditorSearch;
}

export class EditorSession {
  #deps: EditorSessionDeps;

  docs = $state<DocEntry[]>([]);
  /** False when no tree-sitter grammar ships for the file type. */
  outlineSupported = $state(true);
  outline = $state<OutlineEntry[]>([]);
  message = $state("");

  #notificationCenter = new NotificationCenter();

  /** Visible error notifications, oldest first. */
  get notifications(): Notification[] {
    return this.#notificationCenter.items;
  }

  readonly backend: Backend;
  readonly backendKind: "tauri" | "memory";
  #queue = new SerialQueue((error) => this.setMessage(String(error), true));
  #listeners = new ListenerSet<[string, string | null]>();
  #workspaceListeners = new ListenerSet<[string]>();
  #imageCache = new Map<number, ImageData>();
  #outlineTimer: ReturnType<typeof setTimeout> | null = null;
  #messageTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(deps: EditorSessionDeps) {
    this.#deps = deps;
    this.backend = backend;
    this.backendKind = this.backend.kind;
  }

  get #chrome() {
    return this.#deps.chrome();
  }

  get #groups() {
    return this.#deps.groups();
  }

  get #search() {
    return this.#deps.search();
  }

  /** The focused group's pane; document operations act on it. */
  get #pane(): PaneView {
    return this.#groups.pane;
  }

  /** Drops a cached image after its document closes or deletes. */
  forgetImage(id: number): void {
    this.#imageCache.delete(id);
  }

  /** Reports a document change to listeners. Runs locked. */
  emitDocumentChanged(path: string, text: string | null): void {
    this.#listeners.emit(path, text);
  }

  /** Reports a newly opened workspace directory to listeners. */
  emitWorkspaceOpened(path: string): void {
    this.#workspaceListeners.emit(path);
  }

  addDocumentListener(listener: DocumentListener): () => void {
    return this.#listeners.add(listener);
  }

  addWorkspaceListener(listener: WorkspaceListener): () => void {
    return this.#workspaceListeners.add(listener);
  }

  enqueue(operation: () => Promise<void>): Promise<void> {
    return this.#queue.enqueue(operation);
  }

  docsFromBackend(): DocEntry[] {
    return this.backend.docs.map((doc) => ({ ...doc }));
  }

  async refresh(
    mode: RefreshMode = "cursor",
    pane: PaneView = this.#pane,
  ): Promise<void> {
    if (!pane.stats || pane.stats.kind === "image") {
      pane.lines = [];
      pane.rowLines = [];
      return;
    }
    const count = windowLines(pane.viewportLines);
    const viewRows = Math.max(1, pane.viewRows);
    let topRow = pane.topLine;
    if (mode !== "scroll") {
      const cursorRow = pane.filtered
        ? await this.backend.rowOfLine(pane.stats.id, pane.cursor.line)
        : pane.cursor.line;
      if (cursorRow !== null) {
        if (mode === "recenter") {
          topRow = cursorRow - Math.floor(count / 3);
        } else {
          if (cursorRow < topRow) topRow = cursorRow;
          if (cursorRow >= topRow + count) topRow = cursorRow - count + 1;
        }
      }
    }
    topRow = clamp(topRow, 0, Math.max(0, viewRows - 1));
    let lines: string[];
    let rowLines: number[];
    if (pane.filtered) {
      const rows = await this.backend.getFilteredLines(
        pane.stats.id,
        topRow,
        count,
      );
      lines = rows.map((row) => row.text);
      rowLines = rows.map((row) => row.line);
    } else {
      lines = await this.backend.getLines(pane.stats.id, topRow, count);
      rowLines = lines.map((_, index) => topRow + index);
    }
    const cursorLine = clamp(pane.cursor.line, 0, pane.stats.lines - 1);
    const cursorIndex = rowLines.indexOf(cursorLine);
    const cursorText = cursorIndex === -1 ? undefined : lines[cursorIndex];
    pane.topLine = topRow;
    pane.lines = lines;
    pane.rowLines = rowLines;
    pane.cursor = {
      line: cursorLine,
      column:
        cursorText === undefined
          ? pane.cursor.column
          : clamp(pane.cursor.column, 0, charLength(cursorText)),
    };
  }

  async refreshOutlineLocked(stats: StatsView): Promise<void> {
    if (stats.kind === "image" || !treeSitterLanguage(stats.path ?? stats.name)) {
      this.clearOutline();
      return;
    }
    /* Fetch the outline head in window-sized batches: one
     * 10,000-line IPC payload would spike webview memory.
     * The joined text itself is what tree-sitter parses. */
    const headLines = Math.min(OUTLINE_LINE_LIMIT, stats.lines);
    const chunks: string[] = [];
    for (let at = 0; at < headLines; at += MAX_WINDOW_LINES) {
      const batch = await this.backend.getLines(
        stats.id,
        at,
        Math.min(MAX_WINDOW_LINES, headLines - at),
      );
      if (batch.length === 0) break;
      chunks.push(batch.join("\n"));
    }
    const entries = await extractOutline(chunks.join("\n"), stats.path ?? stats.name);
    this.outlineSupported = entries !== null;
    this.outline = entries ?? [];
  }

  async applyStats(
    raw: Stats,
    options: { outline?: boolean } = {},
    pane: PaneView = this.#pane,
  ): Promise<void> {
    const stats = normalizeStats(raw);
    pane.stats = stats;
    this.docs = this.docsFromBackend();
    if (stats.kind === "image") {
      if (pane === this.#pane) this.clearOutline();
      pane.diagnostics = [];
      pane.lspStatus = null;
      pane.lines = [];
      pane.rowLines = [];
      pane.imageData = this.#imageCache.get(stats.id) ?? null;
      pane.imageError = "";
      if (!pane.imageData) {
        try {
          const data = await this.backend.imageData(stats.id);
          this.#imageCache.set(stats.id, data);
          if (pane.stats?.id === stats.id) pane.imageData = data;
        } catch (error) {
          if (pane.stats?.id === stats.id) {
            pane.imageError = String(error).replace(/^Error:\s*/, "");
          }
        }
      }
      await this.syncOtherPanes(stats, pane);
      return;
    }
    pane.imageData = null;
    pane.imageError = "";
    if (pane === this.#pane && options.outline) {
      await this.refreshOutlineLocked(stats);
    } else if (pane === this.#pane && this.#chrome.rightOpen) {
      /* Outline entries must not keep pre-edit line numbers;
       * refresh shortly after typing pauses. */
      if (this.#outlineTimer) clearTimeout(this.#outlineTimer);
      this.#outlineTimer = setTimeout(() => {
        this.#outlineTimer = null;
        if (pane.stats) void this.refreshOutlineLocked(pane.stats);
      }, 300);
    }
    await this.refresh("cursor", pane);
    if (!stats.path || !isSettingsPath(stats.path)) {
      pane.diagnostics = [];
    }
    if (stats.path && this.#listeners.size > 0) {
      const text = isSettingsPath(stats.path)
        ? (await this.backend.getLines(stats.id, 0, stats.lines)).join("\n")
        : null;
      this.#listeners.emit(stats.path, text);
    }
    await this.syncOtherPanes(stats, pane);
  }

  /** A document edited in one group is the same document in
   * every other group showing it: their panes get the new stats
   * and a fresh line window, so no group renders stale text.
   * A filtered pane re-applies its filter when focused instead,
   * because the backend filter index belongs to one query. */
  async syncOtherPanes(stats: StatsView, source: PaneView): Promise<void> {
    for (const group of this.#groups.groups) {
      const pane = group.pane;
      if (pane === source || pane.stats?.id !== stats.id) continue;
      pane.stats = stats;
      pane.diagnostics = source.diagnostics;
      pane.lspStatus = source.lspStatus;
      if (stats.kind === "image") {
        pane.imageData = source.imageData;
        pane.imageError = source.imageError;
        pane.lines = [];
        pane.rowLines = [];
      } else if (!pane.filtered) {
        pane.cursor = {
          line: clamp(pane.cursor.line, 0, Math.max(0, stats.lines - 1)),
          column: pane.cursor.column,
        };
        await this.refresh("scroll", pane);
      }
    }
  }

  resetDocumentView(pane: PaneView = this.#pane): void {
    pane.cursor = { line: 0, column: 0 };
    pane.anchor = null;
    pane.selecting = false;
    pane.topLine = 0;
    pane.matches = [];
    pane.matchQuery = "";
    pane.currentMatch = -1;
    pane.diagnostics = [];
    pane.lspStatus = null;
    pane.completion = null;
    pane.hover = null;
    pane.rename = null;
    pane.references = null;
    pane.codeActions = null;
    pane.signatureHelp = null;
    pane.filterOpen = false;
    pane.filterQuery = "";
    pane.filterTotal = null;
    pane.rowLines = [];
    pane.imageData = null;
    pane.imageError = "";
    pane.findOpen = false;
    pane.findReplaceOpen = false;
    this.#search.stopFollowTail(pane);
  }

  dismissNotification(id: number): void {
    this.#notificationCenter.dismiss(id);
  }

  /* Transient status messages expire instead of reading as
   * current state forever. Errors (sticky) become corner
   * notifications instead: visible in full, dismissible, and
   * never in the way of typing. */
  setMessage(message: string, sticky = false): void {
    if (sticky && message) {
      this.#notificationCenter.push(message.replace(/^Error:\s*/, ""));
      return;
    }
    this.message = message;
    if (this.#messageTimer) clearTimeout(this.#messageTimer);
    this.#messageTimer = null;
    if (message && !sticky) {
      this.#messageTimer = setTimeout(() => {
        this.#messageTimer = null;
        this.setMessage("");
      }, 8000);
    }
  }

  notify(message: string): void {
    this.setMessage(message);
  }

  /** Refreshes outline entries for the active document. */
  refreshOutline(): Promise<void> {
    return this.enqueue(async () => {
      if (this.#pane.stats) await this.refreshOutlineLocked(this.#pane.stats);
    });
  }

  setViewportLines(count: number, groupId?: number): void {
    const pane =
      (groupId === undefined ? undefined : this.#groups.groupById(groupId)?.pane) ??
      this.#pane;
    const bounded = windowLines(count);
    if (count > 0 && bounded !== pane.viewportLines) {
      pane.viewportLines = bounded;
      if (pane === this.#pane) {
        void this.enqueue(() => this.refresh("scroll"));
      }
    }
  }

  /** Applies stats from an edit made outside the editor
   * surface (merge review, agent transaction) to every pane
   * showing that document. */
  acceptExternalStats(raw: Stats): void {
    void this.enqueue(async () => {
      /* Only a pane actually showing the document takes its
       * stats; applying them to the focused pane when the
       * document is an inactive tab would make that pane
       * edit a document its tab row does not name. */
      const pane = this.#groups.groups.find(
        (group) => group.pane.stats?.id === raw.id,
      )?.pane;
      if (pane) await this.applyStats(raw, {}, pane);
      else this.syncDocs();
    });
  }

  syncDocs(): void {
    this.docs = this.docsFromBackend();
  }

  /** No document (or no outline for it) in the focused group. */
  clearOutline(): void {
    this.outline = [];
    this.outlineSupported = false;
  }

  async selectedText(): Promise<string> {
    const sel = this.#pane.selection;
    if (!sel || !this.#pane.stats) return "";
    const lines = await this.backend.getLines(this.#pane.stats.id,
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
}
