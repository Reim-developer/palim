/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  applyLineEnding,
  encodeText,
} from "@palim/editor-core";
import type { Encoding, LineEnding } from "@palim/editor-core";
import type {
  Backend,
  DirectoryEntry,
  DirectoryListing,
  FolderMatch,
  FolderSearchResult,
  ImageData,
  Stats,
} from "@palim/editor-core";
import { isSettingsPath } from "@palim/settings";
import { backend, normalizeStats } from "@/lib/backend";
import type { DocEntry, StatsView } from "@/lib/backend";
import {
  charLength,
  clamp,
  MAX_WINDOW_LINES,
  windowLines,
} from "@/lib/format";
import { hoverPlainText, stripSnippet, wordRangeAt } from "@/lib/lsp";
import { ListenerSet, SerialQueue } from "@/lib/observable";
import { extractOutline } from "@/lib/outline";
import { treeSitterLanguage } from "@/lib/treesitter";
import type { OutlineEntry, Pos, SelectionRange } from "@/lib/format";
import {
  groupLeaf,
  layoutGroupIds,
  neighborGroupId,
  removeFromLayout,
  setLayoutRatio,
  splitLayout,
} from "@/lib/groups";
import type { LayoutNode, SplitOrientation } from "@/lib/groups";
import { LspController } from "@/state/lsp.svelte";
import { NotificationCenter } from "@/state/notifications.svelte";
import { createGroup, PaneView } from "@/state/pane.svelte";
import type { EditorGroup } from "@/state/pane.svelte";
import type { Notification } from "@/state/notifications.svelte";

/* Editor state and every operation on it.
 *
 * Components render this state and call these methods; they hold
 * no document logic. Backend operations are serialized through one
 * queue: each keystroke awaits the backend, and two handlers
 * racing on the same cursor would insert out of order.
 *
 * Editor groups (split editor): the layout is a binary tree of
 * groups, each group owns its tab order and a PaneView. Document
 * operations act on the focused group's pane, so the pane fields
 * below delegate to it; inactive panes keep rendering their own
 * view and are refreshed when their document changes. A document
 * open in several groups is one backend document with several
 * views; it closes only when its last tab closes. */

export type PanelId =
  | "files"
  | "search"
  | "git"
  | "database"
  | "review"
  | "plugins"
  | "layers"
  | "settings";
export type Mode = "insert" | "normal";
export type EncodingMenuFocus = "encoding" | "eol";

type RefreshMode = "cursor" | "scroll" | "recenter";

/** Notified after document operations. `text` carries the full
 * document only for settings files, which are small; other
 * documents report null so the webview never holds them whole. */
export type DocumentListener = (path: string, text: string | null) => void;

/** Notified when the user opens a workspace directory. Settings
 * reloads workspace scope from the new root. */
export type WorkspaceListener = (path: string) => void;

const OUTLINE_LINE_LIMIT = 10000;

export class EditorStore {
  /** Editor groups in creation order; the layout tree decides
   * where each one renders. Reassigned on group changes so tab
   * rows re-render; pane fields are rune state of their own. */
  groups = $state.raw<EditorGroup[]>([createGroup(1)]);
  layout = $state<LayoutNode>(groupLeaf(1));
  activeGroupId = $state(1);
  #nextGroupId = 2;
  #nextSplitId = 1;

  get activeGroup(): EditorGroup {
    return (
      this.groups.find((group) => group.id === this.activeGroupId) ??
      (this.groups[0] as EditorGroup)
    );
  }

  /** The focused group's pane; document operations act on it. */
  get pane(): PaneView {
    return this.activeGroup.pane;
  }

  groupById(id: number): EditorGroup | undefined {
    return this.groups.find((group) => group.id === id);
  }

  /** Group ids in visual (layout) order. */
  get groupOrder(): number[] {
    /* Reading groups makes consumers re-render on tab changes,
     * not only on layout changes. */
    void this.groups;
    return layoutGroupIds(this.layout);
  }

  get stats(): PaneView["stats"] { return this.pane.stats; }
  set stats(value: PaneView["stats"]) { this.pane.stats = value; }
  get topLine(): PaneView["topLine"] { return this.pane.topLine; }
  set topLine(value: PaneView["topLine"]) { this.pane.topLine = value; }
  get cursor(): PaneView["cursor"] { return this.pane.cursor; }
  set cursor(value: PaneView["cursor"]) { this.pane.cursor = value; }
  get anchor(): PaneView["anchor"] { return this.pane.anchor; }
  set anchor(value: PaneView["anchor"]) { this.pane.anchor = value; }
  get selecting(): PaneView["selecting"] { return this.pane.selecting; }
  set selecting(value: PaneView["selecting"]) { this.pane.selecting = value; }
  get lines(): PaneView["lines"] { return this.pane.lines; }
  set lines(value: PaneView["lines"]) { this.pane.lines = value; }
  get rowLines(): PaneView["rowLines"] { return this.pane.rowLines; }
  set rowLines(value: PaneView["rowLines"]) { this.pane.rowLines = value; }
  get filterOpen(): PaneView["filterOpen"] { return this.pane.filterOpen; }
  set filterOpen(value: PaneView["filterOpen"]) { this.pane.filterOpen = value; }
  get filterQuery(): PaneView["filterQuery"] { return this.pane.filterQuery; }
  set filterQuery(value: PaneView["filterQuery"]) { this.pane.filterQuery = value; }
  get filterTotal(): PaneView["filterTotal"] { return this.pane.filterTotal; }
  set filterTotal(value: PaneView["filterTotal"]) { this.pane.filterTotal = value; }
  get followTail(): PaneView["followTail"] { return this.pane.followTail; }
  set followTail(value: PaneView["followTail"]) { this.pane.followTail = value; }
  get matches(): PaneView["matches"] { return this.pane.matches; }
  set matches(value: PaneView["matches"]) { this.pane.matches = value; }
  get matchQuery(): PaneView["matchQuery"] { return this.pane.matchQuery; }
  set matchQuery(value: PaneView["matchQuery"]) { this.pane.matchQuery = value; }
  get findOpen(): PaneView["findOpen"] { return this.pane.findOpen; }
  set findOpen(value: PaneView["findOpen"]) { this.pane.findOpen = value; }
  get findReplaceOpen(): PaneView["findReplaceOpen"] { return this.pane.findReplaceOpen; }
  set findReplaceOpen(value: PaneView["findReplaceOpen"]) { this.pane.findReplaceOpen = value; }
  get findQuery(): PaneView["findQuery"] { return this.pane.findQuery; }
  set findQuery(value: PaneView["findQuery"]) { this.pane.findQuery = value; }
  get findReplacement(): PaneView["findReplacement"] { return this.pane.findReplacement; }
  set findReplacement(value: PaneView["findReplacement"]) { this.pane.findReplacement = value; }
  get currentMatch(): PaneView["currentMatch"] { return this.pane.currentMatch; }
  set currentMatch(value: PaneView["currentMatch"]) { this.pane.currentMatch = value; }
  get imageData(): PaneView["imageData"] { return this.pane.imageData; }
  set imageData(value: PaneView["imageData"]) { this.pane.imageData = value; }
  get imageError(): PaneView["imageError"] { return this.pane.imageError; }
  set imageError(value: PaneView["imageError"]) { this.pane.imageError = value; }
  get diagnostics(): PaneView["diagnostics"] { return this.pane.diagnostics; }
  set diagnostics(value: PaneView["diagnostics"]) { this.pane.diagnostics = value; }
  get lspStatus(): PaneView["lspStatus"] { return this.pane.lspStatus; }
  set lspStatus(value: PaneView["lspStatus"]) { this.pane.lspStatus = value; }
  get completion(): PaneView["completion"] { return this.pane.completion; }
  set completion(value: PaneView["completion"]) { this.pane.completion = value; }
  get hover(): PaneView["hover"] { return this.pane.hover; }
  set hover(value: PaneView["hover"]) { this.pane.hover = value; }
  get rename(): PaneView["rename"] { return this.pane.rename; }
  get references(): PaneView["references"] { return this.pane.references; }
  get codeActions(): PaneView["codeActions"] { return this.pane.codeActions; }
  get signatureHelp(): PaneView["signatureHelp"] { return this.pane.signatureHelp; }
  get viewportLines(): PaneView["viewportLines"] { return this.pane.viewportLines; }
  set viewportLines(value: PaneView["viewportLines"]) { this.pane.viewportLines = value; }

  get selection(): SelectionRange | null { return this.pane.selection; }
  get viewRows(): number { return this.pane.viewRows; }
  get filtered(): boolean { return this.pane.filtered; }
  get isImage(): boolean { return this.pane.isImage; }

  docs = $state<DocEntry[]>([]);
  /** False when no tree-sitter grammar ships for the file type. */
  outlineSupported = $state(true);
  panel = $state<PanelId>("files");
  leftOpen = $state(true);
  rightOpen = $state(false);
  focusMode = $state(false);
  paletteOpen = $state(false);
  /** A menu-bar dropdown is open; it owns the keyboard. */
  menuOpen = $state(false);
  encodingMenu = $state<EncodingMenuFocus | null>(null);
  message = $state("");
  /** Encoding reopen awaiting confirmation, because it
   * discards unsaved edits. */
  pendingEncodingReopen = $state<string | null>(null);
  outline = $state<OutlineEntry[]>([]);
  mode = $state<Mode>("insert");
  /** Dirty document awaiting a Save / Don't Save / Cancel choice. */
  pendingClose = $state<{ id: number; name: string; groupId: number } | null>(
    null,
  );
  /** Further dirty tabs awaiting the same choice, in order:
   * closing a group prompts once per dirty document. */
  #closeQueue: { id: number; groupId: number }[] = [];
  /** Group to remove once its queued closes finish. */
  #closeGroupAfter: number | null = null;
  /** Preview-only save-as name prompt (no native dialog there). */
  saveAsPrompt = $state<{
    id: number;
    name: string;
    closeAfter: boolean;
    groupId: number;
  } | null>(null);
  /** Pending leader/sequence prefix, shown once in the status bar. */
  pendingKeys = $state("");
  /** Open workspace directory, or null before one is opened.
   * The empty path and name mean the picker could not report
   * the folder name; entry paths are then relative to it and
   * no label is shown for it. */
  workspacePath = $state<string | null>(null);
  workspaceName = $state("");
  /** Directory listings by path, fetched lazily on expansion. */
  directoryEntries = $state<Record<string, DirectoryEntry[]>>({});
  truncatedDirectories = $state<string[]>([]);
  expandedDirectories = $state<string[]>([]);
  /** Search in folder (Ctrl+Shift+F). Scope null searches the
   * whole workspace; a path scopes to that folder. */
  searchQuery = $state("");
  searchCaseSensitive = $state(false);
  searchWholeWord = $state(false);
  searchScope = $state<string | null>(null);
  searchResult = $state<FolderSearchResult | null>(null);
  searchBusy = $state(false);
  /** Subfolder paths the Search panel scope selector offers,
   * refreshed when the panel opens. */
  searchScopeOptions = $state<string[]>([]);

  #notificationCenter = new NotificationCenter();

  /** Visible error notifications, oldest first. */
  get notifications(): Notification[] {
    return this.#notificationCenter.items;
  }

  readonly backendKind: "tauri" | "memory";
  #backend: Backend;
  /** Rename, references, code actions, signature help. */
  readonly lsp = new LspController({
    backend,
    pane: () => this.pane,
    enqueue: (operation) => this.#enqueue(operation),
    message: (text, sticky) => this.#setMessage(text, sticky),
    refreshDocuments: () => this.#refreshDocumentsLocked(),
    openLocation: (path, line, column, endColumn) =>
      this.#openLocationLocked(path, line, column, endColumn),
    lineText: (line) => this.lines[this.rowLines.indexOf(line)] ?? "",
    workspaceRoot: () => this.workspacePath || null,
  });
  #queue = new SerialQueue((error) => this.#setMessage(String(error), true));
  #booted = false;
  #listeners = new ListenerSet<[string, string | null]>();
  #workspaceListeners = new ListenerSet<[string]>();
  #imageCache = new Map<number, ImageData>();

  constructor() {
    this.#backend = backend;
    this.backendKind = this.#backend.kind;
  }

  addDocumentListener(listener: DocumentListener): () => void {
    return this.#listeners.add(listener);
  }

  addWorkspaceListener(listener: WorkspaceListener): () => void {
    return this.#workspaceListeners.add(listener);
  }

  /* ------------------------------------------------------------ */
  /* Plumbing                                                      */
  /* ------------------------------------------------------------ */

  #enqueue(operation: () => Promise<void>): Promise<void> {
    return this.#queue.enqueue(operation);
  }

  #docsFromBackend(): DocEntry[] {
    return this.#backend.docs.map((doc) => ({ ...doc }));
  }

  /** Reassigns the groups array so tab rows re-render after a
   * group mutation (tab order, active tab, membership). */
  #touchGroups(): void {
    this.groups = [...this.groups];
  }

  /** Groups showing a document, in visual order. */
  #groupsShowing(id: number): EditorGroup[] {
    return this.groupOrder
      .map((groupId) => this.groupById(groupId))
      .filter(
        (group): group is EditorGroup =>
          group !== undefined && group.tabIds.includes(id),
      );
  }

  async #refresh(mode: RefreshMode = "cursor", pane: PaneView = this.pane): Promise<void> {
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
        ? await this.#backend.rowOfLine(pane.stats.id, pane.cursor.line)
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
      const rows = await this.#backend.getFilteredLines(
        pane.stats.id,
        topRow,
        count,
      );
      lines = rows.map((row) => row.text);
      rowLines = rows.map((row) => row.line);
    } else {
      lines = await this.#backend.getLines(pane.stats.id, topRow, count);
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

  async #refreshOutline(stats: StatsView): Promise<void> {
    if (stats.kind === "image" || !treeSitterLanguage(stats.path ?? stats.name)) {
      this.outlineSupported = false;
      this.outline = [];
      return;
    }
    /* Fetch the outline head in window-sized batches: one
     * 10,000-line IPC payload would spike webview memory.
     * The joined text itself is what tree-sitter parses. */
    const headLines = Math.min(OUTLINE_LINE_LIMIT, stats.lines);
    const chunks: string[] = [];
    for (let at = 0; at < headLines; at += MAX_WINDOW_LINES) {
      const batch = await this.#backend.getLines(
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

  #outlineTimer: ReturnType<typeof setTimeout> | null = null;

  async #applyStats(
    raw: Stats,
    options: { outline?: boolean } = {},
    pane: PaneView = this.pane,
  ): Promise<void> {
    const stats = normalizeStats(raw);
    pane.stats = stats;
    this.docs = this.#docsFromBackend();
    if (stats.kind === "image") {
      if (pane === this.pane) {
        this.outline = [];
        this.outlineSupported = false;
      }
      pane.diagnostics = [];
      pane.lspStatus = null;
      pane.lines = [];
      pane.rowLines = [];
      pane.imageData = this.#imageCache.get(stats.id) ?? null;
      pane.imageError = "";
      if (!pane.imageData) {
        try {
          const data = await this.#backend.imageData(stats.id);
          this.#imageCache.set(stats.id, data);
          if (pane.stats?.id === stats.id) pane.imageData = data;
        } catch (error) {
          if (pane.stats?.id === stats.id) {
            pane.imageError = String(error).replace(/^Error:\s*/, "");
          }
        }
      }
      await this.#syncOtherPanes(stats, pane);
      return;
    }
    pane.imageData = null;
    pane.imageError = "";
    if (pane === this.pane && options.outline) {
      await this.#refreshOutline(stats);
    } else if (pane === this.pane && this.rightOpen) {
      /* Outline entries must not keep pre-edit line numbers;
       * refresh shortly after typing pauses. */
      if (this.#outlineTimer) clearTimeout(this.#outlineTimer);
      this.#outlineTimer = setTimeout(() => {
        this.#outlineTimer = null;
        if (pane.stats) void this.#refreshOutline(pane.stats);
      }, 300);
    }
    await this.#refresh("cursor", pane);
    if (!stats.path || !isSettingsPath(stats.path)) {
      pane.diagnostics = [];
    }
    if (stats.path && this.#listeners.size > 0) {
      const text = isSettingsPath(stats.path)
        ? (await this.#backend.getLines(stats.id, 0, stats.lines)).join("\n")
        : null;
      this.#listeners.emit(stats.path, text);
    }
    await this.#syncOtherPanes(stats, pane);
  }

  /** A document edited in one group is the same document in
   * every other group showing it: their panes get the new stats
   * and a fresh line window, so no group renders stale text.
   * A filtered pane re-applies its filter when focused instead,
   * because the backend filter index belongs to one query. */
  async #syncOtherPanes(stats: StatsView, source: PaneView): Promise<void> {
    for (const group of this.groups) {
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
        await this.#refresh("scroll", pane);
      }
    }
  }

  #resetDocumentView(pane: PaneView = this.pane): void {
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
    this.#stopFollowTail(pane);
  }

  /* Edits move match positions; stale highlights would point at
   * the wrong text, so find results clear on mutation. */
  #findTimer: ReturnType<typeof setTimeout> | null = null;

  #invalidateFind(): void {
    this.matches = [];
    this.currentMatch = -1;
    /* The find bar stays live across edits: re-run shortly
     * after typing pauses instead of showing stale matches. */
    if (this.findOpen && this.findQuery) {
      if (this.#findTimer) clearTimeout(this.#findTimer);
      this.#findTimer = setTimeout(() => {
        this.#findTimer = null;
        void this.runFind(this.findQuery);
      }, 250);
    }
  }

  /* Boot: no document is open until the user opens one (welcome
   * sheet), on either backend. */
  boot(): Promise<void> {
    if (this.#booted) return Promise.resolve();
    this.#booted = true;
    this.#startLspPoll();
    return this.#enqueue(async () => {
      const workspace = await this.#backend.workspace();
      if (workspace) this.#adoptWorkspace(workspace);
      this.docs = (await this.#backend.listDocuments()).map((doc) => ({
        ...doc,
      }));
      const first = this.docs[0];
      if (first) {
        const group = this.activeGroup;
        group.tabIds = this.docs.map((doc) => doc.id);
        group.activeId = first.id;
        this.#touchGroups();
        await this.#applyStats(await this.#backend.activate(first.id), {
          outline: true,
        });
        return;
      }
      await this.#refresh();
    });
  }

  /* ------------------------------------------------------------ */
  /* Chrome state                                                  */
  /* ------------------------------------------------------------ */

  #messageTimer: ReturnType<typeof setTimeout> | null = null;

  dismissNotification(id: number): void {
    this.#notificationCenter.dismiss(id);
  }

  /* Transient status messages expire instead of reading as
   * current state forever. Errors (sticky) become corner
   * notifications instead: visible in full, dismissible, and
   * never in the way of typing. */
  #setMessage(message: string, sticky = false): void {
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
        this.#setMessage("");
      }, 8000);
    }
  }

  notify(message: string): void {
    this.#setMessage(message);
  }

  /** Refreshes outline entries for the active document. */
  refreshOutline(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.stats) await this.#refreshOutline(this.stats);
    });
  }

  /** Clears find results whose query no longer matches. */
  clearFindResults(): void {
    this.#invalidateFind();
  }

  setViewportLines(count: number, groupId?: number): void {
    const pane =
      (groupId === undefined ? undefined : this.groupById(groupId)?.pane) ??
      this.pane;
    const bounded = windowLines(count);
    if (count > 0 && bounded !== pane.viewportLines) {
      pane.viewportLines = bounded;
      if (pane === this.pane) {
        void this.#enqueue(() => this.#refresh("scroll"));
      }
    }
  }

  /** Applies stats from an edit made outside the editor
   * surface (merge review, agent transaction) to every pane
   * showing that document. */
  acceptExternalStats(raw: Stats): void {
    void this.#enqueue(async () => {
      const pane =
        this.groups.find((group) => group.pane.stats?.id === raw.id)?.pane ??
        this.pane;
      await this.#applyStats(raw, {}, pane);
    });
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
    void this.#enqueue(async () => {
      if (open && this.stats) await this.#refreshOutline(this.stats);
      await this.#refresh();
    });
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

  #saveViewState(group: EditorGroup = this.activeGroup): void {
    const pane = group.pane;
    if (!pane.stats) return;
    group.viewStates.set(pane.stats.id, {
      cursor: { ...pane.cursor },
      topLine: pane.topLine,
    });
  }

  /** Adds a tab to a group (once) and makes it the group's
   * active tab. */
  #adoptTab(group: EditorGroup, id: number): void {
    if (!group.tabIds.includes(id)) group.tabIds = [...group.tabIds, id];
    group.activeId = id;
    this.#touchGroups();
  }

  /** Switches the focused group to a document the backend
   * already opened, restoring its cursor and scroll from the
   * last visit in this group. */
  async #switchTo(raw: Stats): Promise<void> {
    const group = this.activeGroup;
    if (this.stats && this.stats.id !== raw.id) this.#saveViewState(group);
    this.#adoptTab(group, raw.id);
    this.#resetDocumentView();
    const saved = group.viewStates.get(raw.id);
    if (saved) {
      this.cursor = { ...saved.cursor };
      this.topLine = saved.topLine;
    }
    this.#setMessage("");
    if (raw.kind === "text") {
      await this.#backend.setFilter(raw.id, null).catch(() => undefined);
    }
    await this.#applyStats(raw, { outline: true });
  }

  /* ------------------------------------------------------------ */
  /* Editor groups (split editor)                                  */
  /* ------------------------------------------------------------ */

  /** Focuses a group: outline, status bar, and commands follow
   * it. A filtered pane re-applies its filter, because the
   * backend filter index holds one query per document. */
  focusGroup(groupId: number): Promise<void> {
    return this.#enqueue(async () => {
      await this.#focusGroupLocked(groupId);
    });
  }

  async #focusGroupLocked(groupId: number): Promise<void> {
    const group = this.groupById(groupId);
    if (!group || groupId === this.activeGroupId) return;
    this.pane.completion = null;
    this.pane.hover = null;
    this.activeGroupId = groupId;
    const pane = group.pane;
    if (pane.stats) {
      if (pane.filtered && pane.filterQuery) {
        const { total } = await this.#backend
          .setFilter(pane.stats.id, pane.filterQuery)
          .catch(() => ({ total: pane.filterTotal ?? 0 }));
        pane.filterTotal = total;
      }
      await this.#refresh("scroll", pane);
      await this.#refreshOutline(pane.stats);
    } else {
      this.outline = [];
      this.outlineSupported = false;
    }
  }

  focusNeighborGroup(direction: 1 | -1): Promise<void> {
    return this.focusGroup(
      neighborGroupId(this.layout, this.activeGroupId, direction),
    );
  }

  /** Ctrl+1, Ctrl+2, ... focus groups in visual order. */
  focusGroupAt(index: number): Promise<void> {
    const groupId = this.groupOrder[index];
    return groupId === undefined
      ? Promise.resolve()
      : this.focusGroup(groupId);
  }

  setSplitRatio(splitId: number, ratio: number): void {
    this.layout = setLayoutRatio(this.layout, splitId, ratio);
  }

  /** Creates a group beside (row) or below (column) a group and
   * focuses it. Returns the new group. */
  #createSplit(
    fromGroupId: number,
    orientation: SplitOrientation,
  ): EditorGroup {
    const group = createGroup(this.#nextGroupId);
    this.#nextGroupId += 1;
    this.groups = [...this.groups, group];
    this.layout = splitLayout(
      this.layout,
      fromGroupId,
      orientation,
      group.id,
      this.#nextSplitId,
    );
    this.#nextSplitId += 1;
    return group;
  }

  /** Copies a pane view into another group: same document, same
   * cursor, scroll, selection, find, and filter. */
  #copyPane(from: PaneView, to: PaneView): void {
    to.stats = from.stats;
    to.topLine = from.topLine;
    to.cursor = { ...from.cursor };
    to.anchor = from.anchor ? { ...from.anchor } : null;
    to.selecting = from.selecting;
    to.lines = [...from.lines];
    to.rowLines = [...from.rowLines];
    to.filterOpen = from.filterOpen;
    to.filterQuery = from.filterQuery;
    to.filterTotal = from.filterTotal;
    to.matches = [...from.matches];
    to.matchQuery = from.matchQuery;
    to.findOpen = from.findOpen;
    to.findReplaceOpen = from.findReplaceOpen;
    to.findQuery = from.findQuery;
    to.findReplacement = from.findReplacement;
    to.currentMatch = from.currentMatch;
    to.imageData = from.imageData;
    to.imageError = from.imageError;
    to.diagnostics = from.diagnostics;
    to.lspStatus = from.lspStatus;
    to.viewportLines = from.viewportLines;
  }

  /** Split editor right/down: the new group shows the same
   * document (or a chosen tab of the source group) with its own
   * view, and takes focus. An empty group splits into another
   * empty group. */
  splitEditor(
    orientation: SplitOrientation,
    docId?: number,
    fromGroupId: number = this.activeGroupId,
  ): Promise<void> {
    return this.#enqueue(async () => {
      const source = this.groupById(fromGroupId) ?? this.activeGroup;
      const targetId = docId ?? source.activeId;
      const group = this.#createSplit(source.id, orientation);
      if (targetId !== null && targetId !== undefined) {
        this.#adoptTab(group, targetId);
        if (source.pane.stats?.id === targetId) {
          this.#copyPane(source.pane, group.pane);
        } else {
          const saved = source.viewStates.get(targetId);
          if (saved) {
            group.pane.cursor = { ...saved.cursor };
            group.pane.topLine = saved.topLine;
          }
          const raw = await this.#backend.activate(targetId);
          await this.#applyStats(raw, {}, group.pane);
        }
      }
      this.activeGroupId = group.id;
      if (group.pane.stats) {
        await this.#refresh("scroll", group.pane);
        await this.#refreshOutline(group.pane.stats);
      }
    });
  }

  /** Open to the side: the document opens in the next group,
   * splitting right first when there is only one group. The
   * source group keeps its tab; the side group gets its own. */
  openPathToSide(path: string): Promise<void> {
    return this.#enqueue(async () => {
      const raw = await this.#backend.open(path);
      await this.#openToSideLocked(raw);
    });
  }

  /** The active document, opened to the side. */
  openActiveToSide(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats) return;
      const raw = await this.#backend.activate(this.stats.id);
      await this.#openToSideLocked(raw);
    });
  }

  async #openToSideLocked(raw: Stats): Promise<void> {
    const order = this.groupOrder;
    let target: EditorGroup;
    if (order.length < 2) {
      target = this.#createSplit(this.activeGroupId, "row");
    } else {
      const nextId = neighborGroupId(this.layout, this.activeGroupId, 1);
      target = this.groupById(nextId) as EditorGroup;
    }
    const sourcePane = this.pane;
    this.activeGroupId = target.id;
    if (target.tabIds.includes(raw.id) && target.pane.stats?.id === raw.id) {
      await this.#refresh("scroll", target.pane);
      await this.#refreshOutline(target.pane.stats);
      return;
    }
    this.#adoptTab(target, raw.id);
    this.#resetDocumentView(target.pane);
    if (sourcePane.stats?.id === raw.id) {
      const cursor = { ...sourcePane.cursor };
      const topLine = sourcePane.topLine;
      await this.#applyStats(raw, { outline: true }, target.pane);
      target.pane.cursor = cursor;
      target.pane.topLine = topLine;
      await this.#refresh("scroll", target.pane);
    } else {
      await this.#applyStats(raw, { outline: true }, target.pane);
    }
  }

  /** Moves a tab to another group (or reorders within one when
   * an index is given for the same group). The target group
   * takes focus with the moved tab active. A source group left
   * empty is removed, unless it is the only group. */
  moveTab(
    docId: number,
    fromGroupId: number,
    toGroupId: number,
    index?: number,
  ): Promise<void> {
    return this.#enqueue(async () => {
      await this.#moveTabLocked(docId, fromGroupId, toGroupId, index);
    });
  }

  async #moveTabLocked(
    docId: number,
    fromGroupId: number,
    toGroupId: number,
    index?: number,
  ): Promise<void> {
    const from = this.groupById(fromGroupId);
    const to = this.groupById(toGroupId);
    if (!from || !to || !from.tabIds.includes(docId)) return;
    if (from === to) {
      const ids = from.tabIds.filter((id) => id !== docId);
      const at = Math.min(index ?? ids.length, ids.length);
      ids.splice(at, 0, docId);
      from.tabIds = ids;
      this.#touchGroups();
      await this.#focusGroupLocked(to.id);
      if (to.activeId !== docId) {
        await this.#switchTo(await this.#backend.activate(docId));
      }
      return;
    }
    const wasActiveInFrom = from.activeId === docId;
    const fromIndex = from.tabIds.indexOf(docId);
    from.tabIds = from.tabIds.filter((id) => id !== docId);
    const ids = to.tabIds.filter((id) => id !== docId);
    const at = Math.min(index ?? ids.length, ids.length);
    ids.splice(at, 0, docId);
    to.tabIds = ids;
    to.activeId = docId;
    /* The moved tab keeps its view: copy the source pane when
     * it was showing the document, else its saved view state. */
    if (from.pane.stats?.id === docId) {
      this.#copyPane(from.pane, to.pane);
    } else {
      const saved = from.viewStates.get(docId);
      this.#resetDocumentView(to.pane);
      if (saved) {
        to.pane.cursor = { ...saved.cursor };
        to.pane.topLine = saved.topLine;
      }
      await this.#applyStats(
        await this.#backend.activate(docId),
        {},
        to.pane,
      );
    }
    from.viewStates.delete(docId);
    if (wasActiveInFrom) {
      const neighbor =
        from.tabIds[Math.min(fromIndex, from.tabIds.length - 1)];
      if (neighbor !== undefined) {
        from.activeId = neighbor;
        await this.#loadGroupTab(from, neighbor);
      } else {
        from.activeId = null;
        this.#clearPane(from.pane);
      }
    }
    this.#touchGroups();
    this.activeGroupId = to.id;
    if (to.pane.stats) {
      await this.#refresh("scroll", to.pane);
      await this.#refreshOutline(to.pane.stats);
    }
    if (from.tabIds.length === 0 && this.groups.length > 1) {
      await this.#removeGroupLocked(from.id);
    }
  }

  /** Drops a tab on a group's edge: split that group and move
   * the tab into the new half. Dropping a group's only tab on
   * its own edge changes nothing. */
  dropTabOnEdge(
    docId: number,
    fromGroupId: number,
    targetGroupId: number,
    edge: "left" | "right" | "top" | "bottom",
  ): Promise<void> {
    return this.#enqueue(async () => {
      const from = this.groupById(fromGroupId);
      const target = this.groupById(targetGroupId);
      if (!from || !target) return;
      if (from === target && from.tabIds.length < 2) return;
      const orientation: SplitOrientation =
        edge === "left" || edge === "right" ? "row" : "column";
      const group = this.#createSplit(target.id, orientation);
      if (edge === "left" || edge === "top") {
        /* The new group was created second; swap the split's
         * children so it renders first. */
        this.layout = this.#swapSplitChildren(this.layout, group.id);
      }
      await this.#moveTabLocked(docId, fromGroupId, group.id);
    });
  }

  #swapSplitChildren(node: LayoutNode, newGroupId: number): LayoutNode {
    if (node.kind === "group") return node;
    if (node.second.kind === "group" && node.second.groupId === newGroupId) {
      return { ...node, first: node.second, second: node.first };
    }
    return {
      ...node,
      first: this.#swapSplitChildren(node.first, newGroupId),
      second: this.#swapSplitChildren(node.second, newGroupId),
    };
  }

  /** Opens a path in a chosen group, splitting it first when an
   * edge is given (explorer drag onto a group or its edge). */
  openPathInGroup(
    path: string,
    groupId: number,
    edge?: "left" | "right" | "top" | "bottom",
  ): Promise<void> {
    return this.#enqueue(async () => {
      let target = this.groupById(groupId) ?? this.activeGroup;
      if (edge) {
        const orientation: SplitOrientation =
          edge === "left" || edge === "right" ? "row" : "column";
        const group = this.#createSplit(target.id, orientation);
        if (edge === "left" || edge === "top") {
          this.layout = this.#swapSplitChildren(this.layout, group.id);
        }
        target = group;
      }
      this.activeGroupId = target.id;
      await this.#switchTo(await this.#backend.open(path));
    });
  }

  /** Loads a group's active tab into its pane without focusing
   * the group (neighbor activation after a tab leaves). */
  async #loadGroupTab(group: EditorGroup, id: number): Promise<void> {
    this.#resetDocumentView(group.pane);
    const saved = group.viewStates.get(id);
    if (saved) {
      group.pane.cursor = { ...saved.cursor };
      group.pane.topLine = saved.topLine;
    }
    await this.#applyStats(await this.#backend.activate(id), {}, group.pane);
  }

  #clearPane(pane: PaneView): void {
    pane.stats = null;
    pane.imageData = null;
    pane.imageError = "";
    pane.diagnostics = [];
    pane.lspStatus = null;
    pane.lines = [];
    pane.rowLines = [];
    pane.anchor = null;
    pane.selecting = false;
    pane.filterOpen = false;
    pane.filterTotal = null;
    pane.completion = null;
    pane.hover = null;
    this.#stopFollowTail(pane);
  }

  /** Removes a group from the layout and focuses a neighbor.
   * The last group stays, empty. Callers close or move its
   * tabs first. */
  async #removeGroupLocked(groupId: number): Promise<void> {
    if (this.groups.length < 2) return;
    const neighbor = neighborGroupId(this.layout, groupId, 1);
    const layout = removeFromLayout(this.layout, groupId);
    if (layout) this.layout = layout;
    const group = this.groupById(groupId);
    if (group) this.#stopFollowTail(group.pane);
    this.groups = this.groups.filter((entry) => entry.id !== groupId);
    if (this.activeGroupId === groupId) {
      this.activeGroupId = neighbor;
      const pane = this.pane;
      if (pane.stats) {
        await this.#refresh("scroll", pane);
        await this.#refreshOutline(pane.stats);
      } else {
        this.outline = [];
        this.outlineSupported = false;
      }
    }
  }

  /** Close editor group: its tabs close, prompting once per
   * dirty document that no other group shows. Documents shown
   * elsewhere only lose this group's tab. */
  closeGroup(groupId: number = this.activeGroupId): Promise<void> {
    return this.#enqueue(async () => {
      const group = this.groupById(groupId);
      if (!group) return;
      if (this.groups.length < 2) {
        /* The only group: close its tabs, keep the empty group. */
        for (const id of [...group.tabIds]) {
          await this.#closeTabLocked(id, group.id);
          if (this.pendingClose) return;
        }
        return;
      }
      this.#closeGroupAfter = groupId;
      for (const id of [...group.tabIds]) {
        await this.#closeTabLocked(id, group.id);
        if (this.pendingClose) return;
      }
      this.#closeGroupAfter = null;
      await this.#removeGroupLocked(groupId);
    });
  }

  openPath(path: string): Promise<void> {
    return this.#enqueue(async () => {
      const raw = await this.#backend.open(path);
      /* Already open in another group: focus that group instead
       * of duplicating the tab here, as VS Code does. */
      if (!this.activeGroup.tabIds.includes(raw.id)) {
        const showing = this.#groupsShowing(raw.id)[0];
        if (showing) {
          await this.#focusGroupLocked(showing.id);
          if (showing.activeId !== raw.id) {
            await this.#switchTo(raw);
          }
          return;
        }
      }
      await this.#switchTo(raw);
    });
  }

  newDocument(): Promise<void> {
    return this.#enqueue(async () => {
      await this.#switchTo(await this.#backend.newDocument());
    });
  }

  /** Native open-file dialog (file input in the preview). The
   * picker runs outside the operation queue, synchronously in
   * the caller's gesture: a picker held in the queue loses the
   * browser's transient activation, and a dismissed picker
   * would block every operation behind it. */
  openFile(): Promise<void> {
    const picked = this.#backend.pickOpenFile();
    return this.#enqueue(async () => {
      const stats = await picked;
      if (stats) await this.#switchTo(stats);
    });
  }

  #adoptWorkspace(listing: DirectoryListing): void {
    this.searchScope = null;
    this.searchResult = null;
    this.searchScopeOptions = [];
    this.workspacePath = listing.path;
    this.workspaceName = listing.name;
    this.directoryEntries = { [listing.path]: listing.entries };
    this.truncatedDirectories = listing.truncated ? [listing.path] : [];
    this.expandedDirectories = [listing.path];
  }

  /** Native open-directory dialog. The chosen directory becomes
   * the workspace: the Files tree lists it and workspace
   * settings resolve from its .palim/settings.json. */
  openDirectory(): Promise<void> {
    /* Picker outside the queue, as in openFile: opening a
     * directory after one is already open must always reach
     * the picker, never wait behind queued operations. */
    const picked = this.#backend.pickOpenDirectory();
    return this.#enqueue(async () => {
      const listing = await picked;
      if (!listing) return;
      this.#adoptWorkspace(listing);
      this.panel = "files";
      this.leftOpen = true;
      this.#workspaceListeners.emit(listing.path);
      await this.#refresh();
    });
  }

  /** Expands or collapses one tree directory, listing it on
   * first expansion only. */
  toggleDirectory(path: string): Promise<void> {
    return this.#enqueue(async () => {
      if (this.expandedDirectories.includes(path)) {
        this.expandedDirectories = this.expandedDirectories.filter(
          (entry) => entry !== path,
        );
        return;
      }
      this.expandedDirectories = [...this.expandedDirectories, path];
      if (!this.directoryEntries[path]) {
        await this.#refreshListing(path);
      }
    });
  }

  async #refreshListing(path: string): Promise<void> {
    const listing = await this.#backend.listDirectory(path);
    this.directoryEntries = {
      ...this.directoryEntries,
      [path]: listing.entries,
    };
    this.truncatedDirectories = listing.truncated
      ? [...new Set([...this.truncatedDirectories, path])]
      : this.truncatedDirectories.filter((entry) => entry !== path);
  }

  /** Re-lists every expanded directory, so external changes
   * appear without reopening the workspace. */
  refreshTree(): Promise<void> {
    return this.#enqueue(async () => {
      for (const path of this.expandedDirectories) {
        await this.#refreshListing(path);
      }
    });
  }

  /** Tree entry activation: directories expand, files open. */
  openEntry(entry: DirectoryEntry): Promise<void> {
    return entry.isDirectory
      ? this.toggleDirectory(entry.path)
      : this.openPath(entry.path);
  }


  /* ------------------------------------------------------------ */
  /* Files panel operations                                        */
  /* ------------------------------------------------------------ */

  /** Tree selection (paths), VS Code style multi-select. */
  selectedPaths = $state<string[]>([]);
  /** Cut/copy clipboard for tree entries. */
  fileClipboard = $state<{ paths: string[]; cut: boolean } | null>(null);
  /** Delete awaiting confirmation because open documents under
   * it have unsaved edits. */
  pendingDelete = $state<{ paths: string[]; dirtyNames: string[] } | null>(
    null,
  );

  collapseAll(): void {
    /* An unnamed workspace has the empty path; it is still
     * open, and its root stays expanded. */
    this.expandedDirectories =
      this.workspacePath !== null ? [this.workspacePath] : [];
  }

  #syncDocs(): void {
    this.docs = this.#docsFromBackend();
  }

  /** Rewrites tree state after a rename/move: workspace root,
   * expanded folders, cached listings, selection, clipboard. */
  #rewriteTreePaths(from: string, to: string): void {
    const rewrite = (path: string): string =>
      path === from || path.startsWith(`${from}/`) || path.startsWith(`${from}\\`)
        ? to + path.slice(from.length)
        : path;
    if (this.workspacePath !== null) {
      this.workspacePath = rewrite(this.workspacePath);
      this.workspaceName =
        this.workspacePath.split(/[\\/]/).filter(Boolean).pop() ??
        this.workspacePath;
    }
    this.expandedDirectories = this.expandedDirectories.map(rewrite);
    const entries: Record<string, DirectoryEntry[]> = {};
    for (const [path, listing] of Object.entries(this.directoryEntries)) {
      entries[rewrite(path)] = listing.map((entry) => ({
        ...entry,
        path: rewrite(entry.path),
      }));
    }
    this.directoryEntries = entries;
    this.truncatedDirectories = this.truncatedDirectories.map(rewrite);
    this.selectedPaths = this.selectedPaths.map(rewrite);
    if (this.fileClipboard) {
      this.fileClipboard = {
        ...this.fileClipboard,
        paths: this.fileClipboard.paths.map(rewrite),
      };
    }
  }

  async #refreshExpanded(): Promise<void> {
    /* The root listing refreshes even while collapsed, so
     * expanding it never shows a stale tree. */
    const paths = new Set(this.expandedDirectories);
    if (this.workspacePath !== null) paths.add(this.workspacePath);
    for (const path of paths) {
      await this.#refreshListing(path).catch(() => undefined);
    }
  }

  async #afterPathChange(from: string, to: string): Promise<void> {
    this.#rewriteTreePaths(from, to);
    this.#syncDocs();
    const moved = new Set<number>();
    for (const group of this.groups) {
      const stats = group.pane.stats;
      if (
        stats?.path &&
        (stats.path === from ||
          stats.path.startsWith(`${from}/`) ||
          stats.path.startsWith(`${from}\\`))
      ) {
        moved.add(stats.id);
      }
    }
    for (const id of moved) {
      const showing = this.#groupsShowing(id)[0];
      if (showing) {
        await this.#applyStats(
          await this.#backend.activate(id),
          {},
          showing.pane,
        );
      }
    }
    await this.#refreshExpanded();
  }

  createEntry(
    parent: string,
    name: string,
    isDirectory: boolean,
  ): Promise<void> {
    return this.#enqueue(async () => {
      const path = await this.#backend.createEntry(parent, name, isDirectory);
      if (!this.expandedDirectories.includes(parent)) {
        this.expandedDirectories = [...this.expandedDirectories, parent];
      }
      await this.#refreshExpanded();
      this.selectedPaths = [path];
      if (!isDirectory) {
        await this.#switchTo(await this.#backend.open(path));
      }
    });
  }

  renameEntry(path: string, newName: string): Promise<void> {
    return this.#enqueue(async () => {
      const target = await this.#backend.renameEntry(path, newName);
      await this.#afterPathChange(path, target);
      this.selectedPaths = [target];
    });
  }

  transferEntries(
    paths: string[],
    destinationDirectory: string,
    copy: boolean,
  ): Promise<void> {
    return this.#enqueue(async () => {
      for (const path of paths) {
        const target = await this.#backend.transferEntry(
          path,
          destinationDirectory,
          copy,
        );
        if (!copy) await this.#afterPathChange(path, target);
      }
      if (!copy) this.fileClipboard = null;
      await this.#refreshExpanded();
    });
  }

  setFileClipboard(paths: string[], cut: boolean): void {
    this.fileClipboard = paths.length > 0 ? { paths: [...paths], cut } : null;
  }

  pasteInto(destinationDirectory: string): Promise<void> {
    const clipboard = this.fileClipboard;
    if (!clipboard) return Promise.resolve();
    return this.transferEntries(
      clipboard.paths,
      destinationDirectory,
      !clipboard.cut,
    );
  }

  /** Delete asks first when unsaved edits live under the target;
   * the desktop moves entries to the system trash. */
  requestDelete(paths: string[]): Promise<void> {
    const dirtyNames = this.docs
      .filter(
        (doc) =>
          doc.dirty &&
          doc.path &&
          paths.some(
            (path) => doc.path === path || doc.path?.startsWith(`${path}/`),
          ),
      )
      .map((doc) => doc.name);
    if (dirtyNames.length > 0) {
      this.pendingDelete = { paths, dirtyNames };
      return Promise.resolve();
    }
    return this.#deleteNow(paths);
  }

  confirmDelete(): Promise<void> {
    const pending = this.pendingDelete;
    this.pendingDelete = null;
    return pending ? this.#deleteNow(pending.paths) : Promise.resolve();
  }

  cancelDelete(): void {
    this.pendingDelete = null;
  }

  #deleteNow(paths: string[]): Promise<void> {
    return this.#enqueue(async () => {
      const before = new Set(this.docs.map((doc) => doc.id));
      await this.#backend.deleteEntries(paths);
      this.#syncDocs();
      const removed = new Set(
        [...before].filter((id) => !this.docs.some((doc) => doc.id === id)),
      );
      this.selectedPaths = this.selectedPaths.filter(
        (path) => !paths.some((target) => path.startsWith(target)),
      );
      if (
        this.workspacePath !== null &&
        this.workspacePath !== "" &&
        paths.some(
          (path) =>
            this.workspacePath === path ||
            this.workspacePath?.startsWith(`${path}/`),
        )
      ) {
        this.workspacePath = null;
        this.workspaceName = "";
        this.directoryEntries = {};
        this.expandedDirectories = [];
      }
      for (const id of removed) this.#imageCache.delete(id);
      for (const group of [...this.groups]) {
        if (!group.tabIds.some((id) => removed.has(id))) continue;
        const activeRemoved =
          group.activeId !== null && removed.has(group.activeId);
        const index = group.tabIds.findIndex((id) => removed.has(id));
        group.tabIds = group.tabIds.filter((id) => !removed.has(id));
        for (const id of removed) group.viewStates.delete(id);
        if (activeRemoved) {
          const neighbor =
            group.tabIds[Math.min(Math.max(index, 0), group.tabIds.length - 1)];
          if (neighbor !== undefined) {
            group.activeId = neighbor;
            await this.#loadGroupTab(group, neighbor);
          } else {
            group.activeId = null;
            this.#clearPane(group.pane);
          }
        }
      }
      this.#touchGroups();
      for (const group of [...this.groups]) {
        if (group.tabIds.length === 0 && this.groups.length > 1) {
          await this.#removeGroupLocked(group.id);
        }
      }
      if (!this.stats) {
        this.outline = [];
        this.outlineSupported = false;
      }
      await this.#refreshExpanded();
    });
  }

  revealEntry(path: string): Promise<void> {
    return this.#enqueue(async () => {
      await this.#backend.revealEntry(path);
    });
  }

  copyPath(path: string, relative: boolean): Promise<void> {
    const text =
      relative &&
      this.workspacePath !== null &&
      path.startsWith(this.workspacePath)
        ? path.slice(this.workspacePath.length).replace(/^[\\/]/, "")
        : path;
    return navigator.clipboard
      .writeText(text)
      .then(() => this.notify(relative ? "Relative path copied" : "Path copied"))
      .catch((error: unknown) => {
        this.#setMessage(String(error), true);
      });
  }

  /** Tab order is per group; the backend document order is
   * creation order and does not change. */
  reorderTabs(ids: number[], groupId: number = this.activeGroupId): void {
    const group = this.groupById(groupId);
    if (!group) return;
    group.tabIds = ids.filter((id) => group.tabIds.includes(id));
    this.#touchGroups();
  }

  /** Close other tabs in a group. Dirty documents shown only
   * here stay; dirty documents shown in another group only
   * lose this group's tab. */
  closeOthers(id: number, groupId: number = this.activeGroupId): Promise<void> {
    return this.#enqueue(async () => {
      const group = this.groupById(groupId);
      if (!group) return;
      let kept = 0;
      for (const tabId of [...group.tabIds]) {
        if (tabId === id) continue;
        const doc = this.docs.find((entry) => entry.id === tabId);
        if (doc?.dirty && this.#groupsShowing(tabId).length < 2) {
          kept += 1;
          continue;
        }
        await this.#closeTabLocked(tabId, group.id);
      }
      if (kept > 0) {
        this.notify(
          `${kept} unsaved tab${kept === 1 ? "" : "s"} kept open`,
        );
      }
    });
  }

  /** Close saved tabs in a group. */
  closeSaved(groupId: number = this.activeGroupId): Promise<void> {
    return this.#enqueue(async () => {
      const group = this.groupById(groupId);
      if (!group) return;
      for (const tabId of [...group.tabIds]) {
        const doc = this.docs.find((entry) => entry.id === tabId);
        if (doc && !doc.dirty) await this.#closeTabLocked(tabId, group.id);
      }
    });
  }

  /** OS-dropped paths on the desktop: folders become the
   * workspace, files open in the group they were dropped on. */
  openDroppedPaths(paths: string[], groupId?: number): Promise<void> {
    return this.#enqueue(async () => {
      if (groupId !== undefined) await this.#focusGroupLocked(groupId);
      for (const path of paths) {
        const listing = await this.#backend
          .listDirectory(path)
          .catch(() => null);
        if (listing) {
          this.#adoptWorkspace(listing);
          this.panel = "files";
          this.leftOpen = true;
          this.#workspaceListeners.emit(listing.path);
        } else {
          await this.#switchTo(await this.#backend.open(path));
        }
      }
      await this.#refresh();
    });
  }

  /** OS-dropped paths onto a tree folder: copied in, VS Code
   * style, never moved out of their origin. */
  copyDroppedPaths(paths: string[], destinationDirectory: string): Promise<void> {
    return this.transferEntries(paths, destinationDirectory, true);
  }

  /** Browser-dropped files in the preview. A single dropped
   * folder becomes the workspace, as on the desktop. */
  importDroppedFiles(
    directory: string | null,
    dropped: {
      files: { path: string; file: File }[];
      directories: string[];
    },
    groupId?: number,
  ): Promise<void> {
    return this.#enqueue(async () => {
      if (groupId !== undefined) await this.#focusGroupLocked(groupId);
      const { opened, workspace } = await this.#backend.importFiles(
        directory,
        dropped.files,
        dropped.directories,
      );
      if (workspace) {
        this.#adoptWorkspace(workspace);
        this.panel = "files";
        this.leftOpen = true;
        this.#workspaceListeners.emit(workspace.path);
      }
      this.#syncDocs();
      for (const stats of opened) this.#adoptTab(this.activeGroup, stats.id);
      const last = opened[opened.length - 1];
      if (last) await this.#switchTo(last);
      await this.#refreshExpanded();
    });
  }

  /** Activates a tab, focusing its group. Without a group, the
   * first group showing the document takes focus. */
  activateTab(id: number, groupId?: number): Promise<void> {
    return this.#enqueue(async () => {
      const group =
        (groupId === undefined ? undefined : this.groupById(groupId)) ??
        this.#groupsShowing(id)[0] ??
        this.activeGroup;
      await this.#focusGroupLocked(group.id);
      if (group.activeId === id && group.pane.stats?.id === id) return;
      await this.#switchTo(await this.#backend.activate(id));
    });
  }

  /** Closes a tab in a group. The document itself closes only
   * when no group shows it; a dirty document then asks first:
   * Save, Don't Save, or Cancel, through `pendingClose`. */
  closeDocument(id: number, groupId: number = this.activeGroupId): Promise<void> {
    return this.#enqueue(async () => {
      await this.#closeTabLocked(id, groupId);
    });
  }

  async #closeTabLocked(id: number, groupId: number): Promise<void> {
    const group = this.groupById(groupId);
    const doc = this.docs.find((entry) => entry.id === id);
    if (!group || !doc || !group.tabIds.includes(id)) return;
    if (this.#groupsShowing(id).length > 1) {
      await this.#removeTabLocked(group, id);
      return;
    }
    if (doc.dirty) {
      if (this.pendingClose) {
        this.#closeQueue.push({ id, groupId });
      } else {
        this.pendingClose = { id: doc.id, name: doc.name, groupId };
      }
      return;
    }
    await this.#closeDocumentLocked(id, false);
  }

  /** Removes one tab from a group without closing the document,
   * activating a neighbor tab in that group. An emptied group
   * is removed unless it is the only group. */
  async #removeTabLocked(group: EditorGroup, id: number): Promise<void> {
    const index = group.tabIds.indexOf(id);
    const wasActive = group.activeId === id;
    group.tabIds = group.tabIds.filter((tabId) => tabId !== id);
    group.viewStates.delete(id);
    if (wasActive) {
      const neighbor =
        group.tabIds[Math.min(Math.max(index, 0), group.tabIds.length - 1)];
      if (neighbor !== undefined) {
        group.activeId = neighbor;
        if (group.id === this.activeGroupId) {
          group.pane.stats = null;
          await this.#switchTo(await this.#backend.activate(neighbor));
        } else {
          await this.#loadGroupTab(group, neighbor);
        }
      } else {
        group.activeId = null;
        this.#clearPane(group.pane);
        if (group.id === this.activeGroupId) {
          this.outline = [];
          this.outlineSupported = false;
        }
      }
    }
    this.#touchGroups();
    if (group.tabIds.length === 0 && this.groups.length > 1) {
      await this.#removeGroupLocked(group.id);
    }
  }

  closeActiveTab(): Promise<void> {
    if (this.stats) return this.closeDocument(this.stats.id);
    /* Ctrl+W on an empty group closes the group. */
    return this.groups.length > 1
      ? this.closeGroup(this.activeGroupId)
      : Promise.resolve();
  }

  confirmClose(action: "save" | "discard" | "cancel"): Promise<void> {
    const pending = this.pendingClose;
    this.pendingClose = null;
    if (!pending) return Promise.resolve();
    if (action === "cancel") {
      /* Cancelling stops the whole close sequence. */
      this.#closeQueue = [];
      this.#closeGroupAfter = null;
      return Promise.resolve();
    }
    const doc = this.docs.find((entry) => entry.id === pending.id);
    const picked =
      action === "save" && doc && doc.path === null
        ? this.#pickSavePath(pending.id)
        : null;
    return this.#enqueue(async () => {
      if (action === "discard") {
        await this.#closeDocumentLocked(pending.id, true);
      } else if (picked) {
        /* Untitled: saving means choosing a path first, then
         * the close completes. Cancelling the picker cancels
         * both, and the queued closes behind it. */
        await this.#saveAsLocked(
          pending.id,
          true,
          pending.groupId,
          await picked,
        );
        if (this.saveAsPrompt) return;
      } else {
        await this.#backend.save(pending.id);
        await this.#closeDocumentLocked(pending.id, false);
      }
      await this.#continueCloseQueue();
    });
  }

  /** After a prompted close resolves, prompt for the next dirty
   * tab in the sequence, then remove the group if that was the
   * point of the sequence. */
  async #continueCloseQueue(): Promise<void> {
    while (this.#closeQueue.length > 0) {
      const next = this.#closeQueue.shift() as { id: number; groupId: number };
      await this.#closeTabLocked(next.id, next.groupId);
      if (this.pendingClose) return;
    }
    if (this.#closeGroupAfter !== null) {
      const groupId = this.#closeGroupAfter;
      this.#closeGroupAfter = null;
      const group = this.groupById(groupId);
      if (group && group.tabIds.length === 0) {
        await this.#removeGroupLocked(groupId);
      }
    }
  }

  /** Closes a document in the backend and removes its tab from
   * every group, activating neighbor tabs where it was active. */
  async #closeDocumentLocked(id: number, discard: boolean): Promise<void> {
    this.#imageCache.delete(id);
    this.docs = (await this.#backend.close(id, discard)).map((doc) => ({
      ...doc,
    }));
    for (const group of [...this.groups]) {
      if (group.tabIds.includes(id)) {
        await this.#removeTabLocked(group, id);
      }
    }
  }

  save(): Promise<void> {
    if (this.stats && !this.isImage && this.stats.path === null) {
      return this.saveAs();
    }
    return this.#enqueue(async () => {
      if (!this.stats || this.isImage) return;
      const stats = await this.#backend.save(this.stats.id);
      this.#setMessage("");
      await this.#applyStats(stats);
    });
  }

  /** Saves a document by id without switching tabs. Used by the
   * Settings UI for a settings document open in another tab. */
  saveDocument(id: number): Promise<void> {
    return this.#enqueue(async () => {
      const stats = await this.#backend.save(id);
      this.docs = this.#docsFromBackend();
      const showing = this.#groupsShowing(id)[0];
      if (showing) {
        await this.#applyStats(stats, {}, showing.pane);
      }
    });
  }

  saveAs(): Promise<void> {
    if (!this.stats || this.isImage) return Promise.resolve();
    const id = this.stats.id;
    const groupId = this.activeGroupId;
    const picked = this.#pickSavePath(id);
    return this.#enqueue(async () => {
      await this.#saveAsLocked(id, false, groupId, await picked);
    });
  }

  /** Save-file picker, started outside the queue in the
   * caller's gesture like the open pickers. */
  #pickSavePath(id: number): Promise<string | null> {
    const doc = this.docs.find((entry) => entry.id === id);
    return doc
      ? this.#backend.pickSaveFile(doc.name)
      : Promise.resolve(null);
  }

  async #saveAsLocked(
    id: number,
    closeAfter: boolean,
    groupId: number = this.activeGroupId,
    pickedPath?: string | null,
  ): Promise<void> {
    const doc = this.docs.find((entry) => entry.id === id);
    if (!doc) return;
    const path =
      pickedPath === undefined
        ? await this.#backend.pickSaveFile(doc.name)
        : pickedPath;
    if (path === null) {
      if (this.#backend.kind === "memory") {
        /* No native dialog in the preview: ask for a name in the
         * page, then download the file under it. */
        this.saveAsPrompt = { id, name: doc.name, closeAfter, groupId };
      }
      return;
    }
    await this.#finishSaveAs(id, path, closeAfter, groupId);
  }

  confirmSaveAs(name: string): Promise<void> {
    const prompt = this.saveAsPrompt;
    const trimmed = name.trim();
    if (!prompt || !trimmed) return Promise.resolve();
    this.saveAsPrompt = null;
    return this.#enqueue(async () => {
      await this.#finishSaveAs(
        prompt.id,
        trimmed,
        prompt.closeAfter,
        prompt.groupId,
      );
      await this.#continueCloseQueue();
      await this.#download(prompt.id);
    });
  }

  cancelSaveAs(): void {
    this.saveAsPrompt = null;
    this.#closeQueue = [];
    this.#closeGroupAfter = null;
  }

  async #finishSaveAs(
    id: number,
    path: string,
    closeAfter: boolean,
    groupId: number = this.activeGroupId,
  ): Promise<void> {
    const stats = await this.#backend.saveAs(id, path);
    this.docs = this.#docsFromBackend();
    const showing = this.#groupsShowing(id)[0];
    if (showing) {
      this.#setMessage("");
      await this.#applyStats(stats, { outline: true }, showing.pane);
    }
    /* A save-as into the workspace tree appears in Files
     * without reopening the directory: refresh every ancestor
     * listing up to the workspace root and expand the chain,
     * so a file created in a collapsed folder is visible, not
     * merely present on disk. */
    /* The backend may resolve the chosen name against the
     * workspace (the preview does), so trust the saved path. */
    const savedPath = stats.path ?? path;
    if (
      this.workspacePath !== null &&
      (this.workspacePath === "" ||
        savedPath.startsWith(`${this.workspacePath}/`) ||
        savedPath.startsWith(`${this.workspacePath}\\`))
    ) {
      const separator = savedPath.includes("\\") ? "\\" : "/";
      const ancestors: string[] = [];
      const parentOf = (known: string): string => {
        const at = known.lastIndexOf(separator);
        return at === -1 ? (this.workspacePath ?? "") : known.slice(0, at);
      };
      let parent = parentOf(savedPath);
      while (parent.length >= this.workspacePath.length) {
        ancestors.unshift(parent);
        if (parent === this.workspacePath) break;
        parent = parentOf(parent);
      }
      for (const ancestor of ancestors) {
        await this.#refreshListing(ancestor).catch(() => undefined);
      }
      this.expandedDirectories = [
        ...new Set([...this.expandedDirectories, ...ancestors]),
      ];
    }
    if (closeAfter) await this.#closeTabLocked(id, groupId);
  }

  /** Preview save: hand the text to the browser as a download. */
  async #download(id: number): Promise<void> {
    const doc = this.docs.find((entry) => entry.id === id);
    if (!doc) return;
    const lines = await this.#backend.getLines(
      id,
      0,
      Number.MAX_SAFE_INTEGER,
    );
    const stats = await this.#backend.activate(id);
    const bytes = encodeText(
      applyLineEnding(lines.join("\n"), stats.line_ending as LineEnding),
      stats.encoding as Encoding,
    );
    const blob = new Blob([bytes.buffer as ArrayBuffer], {
      type: "application/octet-stream",
    });
    const url = URL.createObjectURL(blob);
    const anchor = document.createElement("a");
    anchor.href = url;
    anchor.download = doc.name;
    anchor.click();
    URL.revokeObjectURL(url);
  }

  /** Replaces a whole document as one visible change. Used by
   * the Settings UI when the settings document is open, so the
   * edit goes through the journal like any other. The document
   * need not be the active tab. */
  replaceWholeText(text: string, id?: number): Promise<void> {
    return this.#enqueue(async () => {
      this.#invalidateFind();
      const targetId = id ?? this.stats?.id;
      if (targetId === undefined) return;
      const current = await this.#backend.activate(targetId);
      const lastLine = current.lines - 1;
      const tail = await this.#backend.getLines(targetId, lastLine, 1);
      const deleted = await this.#backend.deleteRange(
        targetId,
        0,
        0,
        lastLine,
        charLength(tail[0] ?? ""),
      );
      const stats = text
        ? await this.#backend.insert(targetId, 0, 0, text)
        : deleted;
      this.docs = this.#docsFromBackend();
      const showing = this.#groupsShowing(targetId)[0];
      if (showing) {
        await this.#applyStats(stats, { outline: true }, showing.pane);
      }
      if (stats.path && this.#listeners.size > 0) {
        const fullText = isSettingsPath(stats.path) ? text : null;
        this.#listeners.emit(stats.path, fullText);
      }
    });
  }

  /** Filtered view is read-only: editing a row whose neighbours
   * are hidden would mislead. Returns true when blocked. */
  #blockedByFilter(): boolean {
    if (!this.filtered) return false;
    this.#setMessage("Clear the filter to edit");
    return true;
  }

  undo(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || this.#blockedByFilter()) return;
      this.#stopFollowTail();
      this.#invalidateFind();
      this.anchor = null;
      this.selecting = false;
      await this.#applyStats(await this.#backend.undo(this.stats.id));
    });
  }

  redo(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || this.#blockedByFilter()) return;
      this.#stopFollowTail();
      this.#invalidateFind();
      this.anchor = null;
      this.selecting = false;
      await this.#applyStats(await this.#backend.redo(this.stats.id));
    });
  }

  /* ------------------------------------------------------------ */
  /* Editing                                                       */
  /* ------------------------------------------------------------ */

  async #deleteSelection(): Promise<boolean> {
    const sel = this.selection;
    if (!sel || !this.stats) return false;
    const stats = await this.#backend.deleteRange(this.stats.id, 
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
    this.completion = null;
    this.hover = null;
    this.pane.references = null;
    this.pane.codeActions = null;
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || this.#blockedByFilter()) return;
      this.#stopFollowTail();
      this.#invalidateFind();
      const sel = this.selection;
      if (sel) {
        await this.#backend.deleteRange(this.stats.id, 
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
      const stats = await this.#backend.insert(this.stats.id, line, column, text);
      const parts = text.split("\n");
      const last = parts[parts.length - 1] ?? "";
      this.cursor =
        parts.length > 1
          ? { line: line + parts.length - 1, column: charLength(last) }
          : { line, column: column + charLength(text) };
      await this.#applyStats(stats);
      if (text === ".") void this.triggerCompletion();
    });
  }

  backspace(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || this.#blockedByFilter()) return;
      this.#stopFollowTail();
      this.#invalidateFind();
      if (await this.#deleteSelection()) return;
      const { line, column } = this.cursor;
      if (column > 0) {
        const stats = await this.#backend.deleteRange(this.stats.id, 
          line,
          column - 1,
          line,
          column,
        );
        this.cursor = { line, column: column - 1 };
        await this.#applyStats(stats);
      } else if (line > 0) {
        const previous = await this.#backend.getLines(this.stats.id, line - 1, 1);
        const previousLength = charLength(previous[0] ?? "");
        const stats = await this.#backend.deleteRange(this.stats.id, 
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
      if (this.isImage) return;
      if (!this.stats || this.#blockedByFilter()) return;
      this.#stopFollowTail();
      this.#invalidateFind();
      if (await this.#deleteSelection()) return;
      const { line, column } = this.cursor;
      const current = this.lines[this.rowLines.indexOf(line)] ?? "";
      if (column < charLength(current)) {
        const stats = await this.#backend.deleteRange(this.stats.id, 
          line,
          column,
          line,
          column + 1,
        );
        await this.#applyStats(stats);
      } else if (line + 1 < this.stats.lines) {
        const stats = await this.#backend.deleteRange(this.stats.id, line, column, line + 1, 0);
        await this.#applyStats(stats);
      }
    });
  }

  moveCursor(line: number, column: number, extend: boolean): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      this.anchor = extend ? (this.anchor ?? { ...this.cursor }) : null;
      let target = clamp(line, 0, this.stats.lines - 1);
      if (this.filtered && target !== this.cursor.line) {
        /* Vertical motion steps through filtered rows. A jump
         * past one row means top/bottom of the view. */
        const row = await this.#backend.rowOfLine(
          this.stats.id,
          this.cursor.line,
        );
        if (row !== null) {
          const delta = target - this.cursor.line;
          const targetRow =
            Math.abs(delta) > 1
              ? delta > 0
                ? this.viewRows - 1
                : 0
              : clamp(row + delta, 0, Math.max(0, this.viewRows - 1));
          const rows = await this.#backend.getFilteredLines(
            this.stats.id,
            targetRow,
            1,
          );
          if (rows[0]) target = rows[0].line;
        }
      }
      this.cursor = { line: target, column: Math.max(0, column) };
      await this.#refresh();
    });
  }

  goTo(line: number, column: number): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (this.stats && this.filtered) {
        const row = await this.#backend.rowOfLine(this.stats.id, line);
        if (row === null) await this.#clearFilterLocked();
      }
      this.cursor = { line, column };
      this.anchor = null;
      this.selecting = false;
      await this.#refresh("recenter");
    });
  }

  wordMove(direction: 1 | -1): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      /* Fetch a window around the cursor, never the whole
       * document: word motion in a huge log stays O(window).
       * The window doubles while the target sits on its edge. */
      let span = MAX_WINDOW_LINES / 2;
      for (;;) {
        const start = Math.max(0, this.cursor.line - span);
        const lines = await this.#backend.getLines(
          this.stats.id,
          start,
          span * 2 + 1,
        );
        const flat: { line: number; column: number; ch: string }[] = [];
        lines.forEach((text, offset) => {
          const line = start + offset;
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
        const atEdge =
          (direction > 0 &&
            target.line >= start + lines.length - 1 &&
            start + lines.length < this.stats.lines) ||
          (direction < 0 && target.line <= start && start > 0);
        if (atEdge && span < 102400) {
          span *= 4;
          continue;
        }
        this.anchor = this.selecting
          ? (this.anchor ?? { ...this.cursor })
          : null;
        this.cursor = { line: target.line, column: target.column };
        await this.#refresh();
        return;
      }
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
      if (this.isImage) return;
      if (!this.stats) return;
      const last = await this.#backend.getLines(this.stats.id, this.stats.lines - 1, 1);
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
    if (!sel || !this.stats) return "";
    const lines = await this.#backend.getLines(this.stats.id, 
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
      if (this.isImage) return;
      if (this.#blockedByFilter()) return;
      this.#invalidateFind();
      const text = await this.#selectedText();
      if (text && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
      }
      if (text) await this.#deleteSelection();
    });
  }

  paste(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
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
    this.lsp.closePopups();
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

  scrollBy(deltaLines: number, groupId?: number): Promise<void> {
    return this.#enqueue(async () => {
      const pane =
        (groupId === undefined
          ? undefined
          : this.groupById(groupId)?.pane) ?? this.pane;
      if (pane.isImage || !pane.stats) return;
      if (deltaLines < 0) this.#stopFollowTail(pane);
      pane.topLine = clamp(
        pane.topLine + deltaLines,
        0,
        Math.max(0, pane.viewRows - 1),
      );
      await this.#refresh("scroll", pane);
    });
  }

  scrollTo(topLine: number, groupId?: number): Promise<void> {
    return this.#enqueue(async () => {
      const pane =
        (groupId === undefined
          ? undefined
          : this.groupById(groupId)?.pane) ?? this.pane;
      if (pane.isImage) return;
      if (topLine < pane.viewRows - pane.viewportLines) {
        this.#stopFollowTail(pane);
      }
      pane.topLine = topLine;
      await this.#refresh("scroll", pane);
    });
  }

  /* ------------------------------------------------------------ */
  /* Log filter and tail following                                 */
  /* ------------------------------------------------------------ */

  openFilter(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      this.filterOpen = true;
      if (this.filterQuery) await this.#applyFilterLocked(this.filterQuery);
    });
  }

  async #applyFilterLocked(query: string): Promise<void> {
    if (!this.stats) return;
    this.filterQuery = query;
    if (!query) {
      await this.#clearFilterLocked();
      return;
    }
    const { total } = await this.#backend.setFilter(this.stats.id, query);
    this.filterTotal = total;
    this.topLine = 0;
    const rows = await this.#backend.getFilteredLines(this.stats.id, 0, 1);
    if (rows[0]) {
      this.cursor = { line: rows[0].line, column: 0 };
      this.anchor = null;
      this.selecting = false;
    }
    await this.#refresh("scroll");
  }

  applyFilter(query: string): Promise<void> {
    return this.#enqueue(() => this.#applyFilterLocked(query));
  }

  async #clearFilterLocked(): Promise<void> {
    if (this.stats) {
      await this.#backend.setFilter(this.stats.id, null).catch(() => undefined);
    }
    this.filterTotal = null;
    this.topLine = clamp(
      this.cursor.line - Math.floor(this.viewportLines / 3),
      0,
      Math.max(0, (this.stats?.lines ?? 1) - 1),
    );
  }

  closeFilter(): Promise<void> {
    return this.#enqueue(async () => {
      this.filterOpen = false;
      await this.#clearFilterLocked();
      await this.#refresh("scroll");
    });
  }

  #tailTimers = new Map<PaneView, ReturnType<typeof setInterval>>();
  #tailPollQueued = new Set<PaneView>();

  #stopFollowTail(pane: PaneView = this.pane): void {
    pane.followTail = false;
    const timer = this.#tailTimers.get(pane);
    if (timer) clearInterval(timer);
    this.#tailTimers.delete(pane);
  }

  toggleFollowTail(): void {
    if (this.isImage) return;
    const pane = this.pane;
    if (pane.followTail) {
      this.#stopFollowTail(pane);
      return;
    }
    if (!pane.stats) return;
    if (this.backendKind !== "tauri" || pane.stats.path === null) {
      this.#setMessage("Follow tail needs a file on disk");
      return;
    }
    if (pane.stats.dirty) {
      this.#setMessage("Save before following the tail");
      return;
    }
    if (pane.stats.encoding !== "UTF-8") {
      this.#setMessage("Follow tail needs plain UTF-8");
      return;
    }
    pane.followTail = true;
    const timer = setInterval(() => {
      if (this.#tailPollQueued.has(pane) || document.hidden) return;
      this.#tailPollQueued.add(pane);
      void this.#enqueue(async () => {
        this.#tailPollQueued.delete(pane);
        await this.#pollTailLocked(pane);
      });
    }, 750);
    this.#tailTimers.set(pane, timer);
    void this.#enqueue(async () => {
      await this.#pollTailLocked(pane, true);
    });
  }

  async #pollTailLocked(pane: PaneView, pin = false): Promise<void> {
    if (!pane.stats || !pane.followTail) return;
    const id = pane.stats.id;
    const wasAtLastLine = pane.cursor.line >= pane.stats.lines - 1;
    const result = await this.#backend.pollTail(id);
    if (!pane.stats || pane.stats.id !== id) return;
    if (result.outcome === "unchanged" && !pin) return;
    if (result.outcome === "changed") {
      this.#stopFollowTail(pane);
      this.#setMessage(
        "File changed on disk in a way that is not an append; reopen to continue",
        true,
      );
      return;
    }
    pane.stats = normalizeStats(result.stats);
    this.docs = this.#docsFromBackend();
    if (result.filterTotal !== null) pane.filterTotal = result.filterTotal;
    if (wasAtLastLine) {
      pane.cursor = { line: pane.stats.lines - 1, column: 0 };
    }
    pane.topLine = Math.max(0, pane.viewRows - pane.viewportLines);
    await this.#refresh("scroll", pane);
    await this.#syncOtherPanes(pane.stats, pane);
  }


  /* ------------------------------------------------------------ */
  /* Search in folder                                              */
  /* ------------------------------------------------------------ */

  #searchGeneration = 0;
  #searchTimer: ReturnType<typeof setTimeout> | null = null;

  /** Opens the Search panel. A scope path limits the search
   * to that folder; null searches the workspace; omitting it
   * keeps the current scope. A single-line selection becomes
   * the query. */
  openSearch(scope?: string | null): Promise<void> {
    this.focusMode = false;
    if (scope !== undefined) this.searchScope = scope;
    this.showPanel("search");
    void this.refreshSearchScopes();
    return this.#enqueue(async () => {
      const selected = await this.#selectedText();
      if (selected && !selected.includes("\n")) {
        this.searchQuery = selected;
      }
      if (this.searchQuery) void this.runFolderSearch();
    });
  }

  /** Debounced search while typing in the panel. */
  scheduleFolderSearch(): void {
    if (this.#searchTimer) clearTimeout(this.#searchTimer);
    this.#searchTimer = setTimeout(() => {
      this.#searchTimer = null;
      void this.runFolderSearch();
    }, 250);
  }

  /** Runs the folder search in the backend. Not serialized
   * with edits: a large tree must not block typing, and a
   * stale result never overwrites a newer query. */
  async runFolderSearch(): Promise<void> {
    const root = this.searchScope ?? this.workspacePath;
    const query = this.searchQuery;
    if (root === null || !query) {
      this.searchResult = null;
      this.searchBusy = false;
      return;
    }
    const generation = ++this.#searchGeneration;
    this.searchBusy = true;
    try {
      const result = await this.#backend.searchFolder(root, query, {
        caseSensitive: this.searchCaseSensitive,
        wholeWord: this.searchWholeWord,
      });
      if (generation !== this.#searchGeneration) return;
      this.searchResult = result;
    } catch (error) {
      if (generation !== this.#searchGeneration) return;
      this.searchResult = null;
      this.#setMessage(String(error), true);
    } finally {
      if (generation === this.#searchGeneration) {
        this.searchBusy = false;
      }
    }
  }

  toggleSearchCase(): void {
    this.searchCaseSensitive = !this.searchCaseSensitive;
    void this.runFolderSearch();
  }

  toggleSearchWholeWord(): void {
    this.searchWholeWord = !this.searchWholeWord;
    void this.runFolderSearch();
  }

  clearSearchScope(): void {
    this.setSearchScope(null);
  }

  /** Scopes the folder search to a subfolder, or to the whole
   * workspace with null, and searches again. */
  setSearchScope(scope: string | null): void {
    this.searchScope = scope;
    void this.runFolderSearch();
  }

  /** Lists the workspace subfolders for the scope selector:
   * a bounded walk over backend listings, skipping repository
   * internals. Runs off the operation queue; a stale walk for
   * a previous workspace never overwrites the current one. */
  async refreshSearchScopes(): Promise<void> {
    const root = this.workspacePath;
    if (root === null) {
      this.searchScopeOptions = [];
      return;
    }
    const found: string[] = [];
    const queue = [root];
    while (queue.length > 0 && found.length < 500) {
      const directory = queue.shift() as string;
      const listing = await this.#backend
        .listDirectory(directory)
        .catch(() => null);
      if (!listing) continue;
      for (const entry of listing.entries) {
        if (!entry.isDirectory || entry.name === ".git") continue;
        found.push(entry.path);
        queue.push(entry.path);
      }
    }
    if (this.workspacePath !== root) return;
    found.sort((a, b) => a.localeCompare(b));
    this.searchScopeOptions = found;
  }

  /** Opens a search match and selects it in the editor. */
  openSearchMatch(match: FolderMatch): Promise<void> {
    return this.#enqueue(async () => {
      await this.#switchTo(await this.#backend.open(match.path));
      this.anchor = { line: match.line, column: match.column };
      this.cursor = { line: match.line, column: match.endColumn };
      this.selecting = false;
      await this.#refresh("recenter");
    });
  }

  /* ------------------------------------------------------------ */
  /* Language server                                               */
  /* ------------------------------------------------------------ */

  #lspTimer: ReturnType<typeof setInterval> | null = null;

  /* Diagnostics publish asynchronously after edits; poll the
   * backend while a supported document is active. The IPC is
   * two small calls, and only on desktop. */
  #startLspPoll(): void {
    if (this.backendKind !== "tauri" || this.#lspTimer) return;
    this.#lspTimer = setInterval(() => {
      if (document.hidden) return;
      for (const group of this.groups) {
        const pane = group.pane;
        if (!pane.stats?.path || pane.isImage) continue;
        if (isSettingsPath(pane.stats.path)) continue;
        const id = pane.stats.id;
        void (async () => {
          try {
            const [status, diagnostics] = await Promise.all([
              this.#backend.lspStatus(id),
              this.#backend.lspDiagnostics(id),
            ]);
            if (!pane.stats || pane.stats.id !== id) return;
            pane.lspStatus = status.state === "unsupported" ? null : status;
            pane.diagnostics = diagnostics.map((diagnostic) => ({
              severity: diagnostic.severity,
              message: diagnostic.source
                ? `${diagnostic.message} [${diagnostic.source}]`
                : diagnostic.message,
              start: diagnostic.line * 100000 + diagnostic.column,
              end: diagnostic.endLine * 100000 + diagnostic.endColumn,
              line: diagnostic.line,
              column: diagnostic.column,
              endLine: diagnostic.endLine,
              endColumn: diagnostic.endColumn,
            }));
          } catch {
            /* A poll failure is not an edit failure; the next
             * tick retries and status reports the server. */
          }
        })();
      }
    }, 900);
  }

  /** Completion at the cursor (Ctrl+Space, or after a dot). */
  triggerCompletion(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || this.filtered) return;
      const { line, column } = this.cursor;
      try {
        const items = await this.#backend.lspCompletion(
          this.stats.id,
          line,
          column,
        );
        if (items.length === 0) {
          this.completion = null;
          const status = await this.#backend.lspStatus(this.stats.id);
          if (status.state === "unavailable") {
            this.#setMessage(status.message, true);
          }
          return;
        }
        this.hover = null;
        this.completion = { items, index: 0, line, column };
      } catch (error) {
        this.#setMessage(String(error), true);
      }
    });
  }

  moveCompletion(delta: 1 | -1): void {
    if (!this.completion) return;
    const count = this.completion.items.length;
    this.completion = {
      ...this.completion,
      index: (this.completion.index + delta + count) % count,
    };
  }

  closeCompletion(): void {
    this.completion = null;
  }

  /** Inserts the selected completion, replacing the server's
   * text-edit range or the word at the cursor. */
  acceptCompletion(): Promise<void> {
    const completion = this.completion;
    this.completion = null;
    if (!completion) return Promise.resolve();
    const item = completion.items[completion.index];
    if (!item) return Promise.resolve();
    return this.#enqueue(async () => {
      if (!this.stats || this.#blockedByFilter()) return;
      const lineText =
        this.lines[this.rowLines.indexOf(completion.line)] ?? "";
      const range = item.range
        ? {
            start: item.range.startColumn,
            end: item.range.endColumn,
          }
        : wordRangeAt(lineText, completion.column);
      if (range.end > range.start) {
        await this.#backend.deleteRange(
          this.stats.id,
          completion.line,
          range.start,
          completion.line,
          range.end,
        );
      }
      const text = stripSnippet(item.insertText);
      const stats = await this.#backend.insert(
        this.stats.id,
        completion.line,
        range.start,
        text,
      );
      this.cursor = {
        line: completion.line,
        column: range.start + charLength(text),
      };
      this.anchor = null;
      this.selecting = false;
      this.#invalidateFind();
      await this.#applyStats(stats);
    });
  }

  /** Hover at a position (default: the cursor). */
  showHover(pos?: Pos): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      const target = pos ?? this.cursor;
      try {
        const hover = await this.#backend.lspHover(
          this.stats.id,
          target.line,
          target.column,
        );
        this.hover = hover
          ? {
              text: hoverPlainText(hover.text),
              line: target.line,
              column: target.column,
            }
          : null;
        if (!hover) {
          const status = await this.#backend.lspStatus(this.stats.id);
          if (status.state === "unavailable") {
            this.#setMessage(status.message, true);
          }
        }
      } catch (error) {
        this.#setMessage(String(error), true);
      }
    });
  }

  closeHover(): void {
    this.hover = null;
  }

  /** Go to definition at a position (default: the cursor).
   * Opens the target file in a tab when it is another file. */
  goToDefinition(pos?: Pos): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      const target = pos ?? this.cursor;
      try {
        const locations = await this.#backend.lspDefinition(
          this.stats.id,
          target.line,
          target.column,
        );
        const location = locations[0];
        if (!location) {
          const status = await this.#backend.lspStatus(this.stats.id);
          this.#setMessage(
            status.state === "unavailable"
              ? status.message
              : "No definition found",
            status.state === "unavailable",
          );
          return;
        }
        this.hover = null;
        this.completion = null;
        if (location.path !== this.stats.path) {
          await this.#switchTo(await this.#backend.open(location.path));
        }
        this.cursor = { line: location.line, column: location.column };
        this.anchor = null;
        this.selecting = false;
        await this.#refresh("recenter");
      } catch (error) {
        this.#setMessage(String(error), true);
      }
    });
  }

  /* Rename, references, code actions, and signature help
   * live in the LSP controller: callers use editor.lsp.*
   * directly, with no delegating layer here. */

  /** Reloads every pane's document after a workspace edit
   * changed open files under them. Runs locked. */
  async #refreshDocumentsLocked(): Promise<void> {
    this.docs = (await this.#backend.listDocuments()).map((doc) => ({ ...doc }));
    const refreshed = new Set<number>();
    for (const group of this.groups) {
      const pane = group.pane;
      if (!pane.stats || pane.isImage || refreshed.has(pane.stats.id)) continue;
      refreshed.add(pane.stats.id);
      await this.#applyStats(await this.#backend.activate(pane.stats.id), {}, pane);
    }
  }

  /** Opens a location and selects its span. Runs locked. */
  async #openLocationLocked(
    path: string,
    line: number,
    column: number,
    endColumn: number,
  ): Promise<void> {
    if (path !== this.stats?.path) {
      await this.#switchTo(await this.#backend.open(path));
    }
    this.anchor = endColumn > column ? { line, column } : null;
    this.cursor = { line, column: endColumn };
    this.selecting = false;
    await this.#refresh("recenter");
  }

  /* ------------------------------------------------------------ */
  /* Find, replace, encoding                                       */
  /* ------------------------------------------------------------ */

  /** Opens the in-editor find bar. A single-line selection
   * becomes the query; an explicit query wins over both. */
  openFind(options: { replace?: boolean; query?: string } = {}): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      this.findOpen = true;
      if (options.replace) this.findReplaceOpen = true;
      let query = options.query;
      if (query === undefined) {
        const selected = await this.#selectedText();
        if (selected && !selected.includes("\n")) query = selected;
      }
      if (query !== undefined) this.findQuery = query;
      if (this.findQuery) await this.#runFindLocked(this.findQuery, true);
    });
  }

  closeFind(): void {
    this.findOpen = false;
    this.findReplaceOpen = false;
    this.matches = [];
    this.matchQuery = "";
    this.currentMatch = -1;
  }

  async #runFindLocked(query: string, jump: boolean): Promise<void> {
    this.findQuery = query;
    if (!this.stats || this.isImage || !query) {
      this.matches = [];
      this.matchQuery = query;
      this.currentMatch = -1;
      return;
    }
    const { matches } = await this.#backend.find(this.stats.id, query);
    this.matches = matches;
    this.matchQuery = query;
    if (matches.length === 0) {
      this.currentMatch = -1;
      return;
    }
    const at = matches.findIndex(
      (match) =>
        match.line > this.cursor.line ||
        (match.line === this.cursor.line &&
          match.column >= this.cursor.column),
    );
    this.currentMatch = at === -1 ? 0 : at;
    if (jump) await this.#goToMatchLocked(this.currentMatch);
  }

  runFind(query: string, jump = false): Promise<void> {
    return this.#enqueue(() => this.#runFindLocked(query, jump));
  }

  async #goToMatchLocked(index: number): Promise<void> {
    const match = this.matches[index];
    if (!match) return;
    this.currentMatch = index;
    this.anchor = { line: match.line, column: match.column };
    this.cursor = {
      line: match.line,
      column: match.column + charLength(this.matchQuery),
    };
    this.selecting = false;
    await this.#refresh("recenter");
  }

  findStep(direction: 1 | -1): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats) return;
      if (!this.findOpen || this.matches.length === 0) {
        this.findOpen = true;
        if (this.findQuery) await this.#runFindLocked(this.findQuery, true);
        return;
      }
      const next =
        (this.currentMatch + direction + this.matches.length) %
        this.matches.length;
      await this.#goToMatchLocked(next);
    });
  }

  replaceAll(query: string, replacement: string): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (!this.stats || !query || this.#blockedByFilter()) return;
      const result = await this.#backend.replaceAll(this.stats.id, query, replacement);
      await this.#applyStats(result.stats);
      this.#setMessage(
        result.replaced === 0
          ? "No matches to replace"
          : `Replaced ${result.replaced} occurrence${result.replaced === 1 ? "" : "s"} (one undo step)`,
      );
      await this.#runFindLocked(query, false);
    });
  }

  applyEncoding(
    encoding: string,
    mode: "convert" | "reopen",
  ): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      this.#invalidateFind();
      this.encodingMenu = null;
      if (mode === "reopen" && this.stats?.dirty) {
        /* In-app confirmation, not a native dialog: the choice
         * is made in DocumentDialogs and resumes here. */
        this.pendingEncodingReopen = encoding;
        return;
      }
      if (!this.stats) return;
      await this.#applyStats(
        await this.#backend.setEncoding(this.stats.id, encoding, mode),
      );
    });
  }

  confirmEncodingReopen(): Promise<void> {
    const encoding = this.pendingEncodingReopen;
    this.pendingEncodingReopen = null;
    if (!encoding) return Promise.resolve();
    return this.#enqueue(async () => {
      if (!this.stats) return;
      await this.#applyStats(
        await this.#backend.setEncoding(this.stats.id, encoding, "reopen"),
      );
    });
  }

  cancelEncodingReopen(): void {
    this.pendingEncodingReopen = null;
  }

  applyLineEnding(lineEnding: string): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      this.encodingMenu = null;
      if (!this.stats) return;
      await this.#applyStats(
        await this.#backend.setLineEnding(this.stats.id, lineEnding),
      );
    });
  }
}

export const editor = new EditorStore();
