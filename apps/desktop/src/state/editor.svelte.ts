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
  LspCompletion,
  LspStatus,
  Match,
  Stats,
} from "@palim/editor-core";
import { isSettingsPath } from "@palim/settings";
import type { Diagnostic } from "@palim/settings";
import { backend, normalizeStats } from "@/lib/backend";
import type { DocEntry, StatsView } from "@/lib/backend";
import {
  charLength,
  clamp,
  MAX_WINDOW_LINES,
  selectionRange,
  windowLines,
} from "@/lib/format";
import { hoverPlainText, stripSnippet, wordRangeAt } from "@/lib/lsp";
import { ListenerSet, SerialQueue } from "@/lib/observable";
import { extractOutline } from "@/lib/outline";
import { treeSitterLanguage } from "@/lib/treesitter";
import type { OutlineEntry, Pos, SelectionRange } from "@/lib/format";
import { NotificationCenter } from "@/state/notifications.svelte";
import type { Notification } from "@/state/notifications.svelte";

/* Editor state and every operation on it.
 *
 * Components render this state and call these methods; they hold
 * no document logic. Backend operations are serialized through one
 * queue: each keystroke awaits the backend, and two handlers
 * racing on the same cursor would insert out of order. The webview
 * only ever holds the visible window of lines (`lines` at
 * `topLine`). */

export type PanelId = "files" | "search" | "layers" | "settings";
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
  stats = $state<StatsView | null>(null);
  docs = $state<DocEntry[]>([]);
  topLine = $state(0);
  cursor = $state<Pos>({ line: 0, column: 0 });
  anchor = $state<Pos | null>(null);
  selecting = $state(false);
  lines = $state<string[]>([]);
  /** Original line number per rendered row; identity unfiltered. */
  rowLines = $state<number[]>([]);
  /** Log filter bar: only matching lines render, gutter keeps
   * original numbers. The view is read-only while filtered. */
  filterOpen = $state(false);
  filterQuery = $state("");
  /** Matching-line count, or null when unfiltered. */
  filterTotal = $state<number | null>(null);
  /** Tail following (tail -f) for the active document. */
  followTail = $state(false);
  matches = $state<Match[]>([]);
  matchQuery = $state("");
  /** In-editor find bar (Ctrl+F), not a side panel. */
  findOpen = $state(false);
  findReplaceOpen = $state(false);
  findQuery = $state("");
  findReplacement = $state("");
  /** Index into matches, or -1 before the first jump. */
  currentMatch = $state(-1);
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
  /** Image bytes for the active image document, loaded once
   * per document and cached across tab switches. */
  imageData = $state<ImageData | null>(null);
  /** Why the active image cannot be shown, when it cannot. */
  imageError = $state("");
  /** Diagnostics for the active document: settings schema
   * problems, or language-server diagnostics. One list, one
   * rendering path. */
  diagnostics = $state<Diagnostic[]>([]);
  /** Language-server state for the active document. */
  lspStatus = $state<LspStatus | null>(null);
  /** Open completion popup, anchored at the cursor it was
   * requested for. */
  completion = $state<{
    items: LspCompletion[];
    index: number;
    line: number;
    column: number;
  } | null>(null);
  /** Open hover tooltip. */
  hover = $state<{ text: string; line: number; column: number } | null>(null);
  mode = $state<Mode>("insert");
  /** Dirty document awaiting a Save / Don't Save / Cancel choice. */
  pendingClose = $state<{ id: number; name: string } | null>(null);
  /** Preview-only save-as name prompt (no native dialog there). */
  saveAsPrompt = $state<{
    id: number;
    name: string;
    closeAfter: boolean;
  } | null>(null);
  /** Pending leader/sequence prefix, shown once in the status bar. */
  pendingKeys = $state("");
  viewportLines = $state(40);
  /** Open workspace directory, or null before one is opened. */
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

  selection: SelectionRange | null = $derived(
    selectionRange(this.anchor, this.cursor),
  );

  /** Rows in the current view: filtered count or all lines. */
  viewRows: number = $derived(
    this.filterTotal ?? this.stats?.lines ?? 0,
  );
  filtered: boolean = $derived(this.filterTotal !== null);
  /** The active document is a read-only image view. */
  isImage: boolean = $derived(this.stats?.kind === "image");

  #notificationCenter = new NotificationCenter();

  /** Visible error notifications, oldest first. */
  get notifications(): Notification[] {
    return this.#notificationCenter.items;
  }

  readonly backendKind: "tauri" | "memory";
  #backend: Backend;
  #queue = new SerialQueue((error) => this.#setMessage(String(error), true));
  #booted = false;
  #listeners = new ListenerSet<[string, string | null]>();
  #workspaceListeners = new ListenerSet<[string]>();
  #imageCache = new Map<number, ImageData>();
  /** Cursor and scroll per tab, restored on switch. */
  #viewStates = new Map<
    number,
    { cursor: Pos; topLine: number }
  >();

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

  async #refresh(mode: RefreshMode = "cursor"): Promise<void> {
    if (!this.stats || this.stats.kind === "image") {
      this.lines = [];
      this.rowLines = [];
      return;
    }
    const count = windowLines(this.viewportLines);
    const viewRows = Math.max(1, this.viewRows);
    let topRow = this.topLine;
    if (mode !== "scroll") {
      const cursorRow = this.filtered
        ? await this.#backend.rowOfLine(this.stats.id, this.cursor.line)
        : this.cursor.line;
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
    if (this.filtered) {
      const rows = await this.#backend.getFilteredLines(
        this.stats.id,
        topRow,
        count,
      );
      lines = rows.map((row) => row.text);
      rowLines = rows.map((row) => row.line);
    } else {
      lines = await this.#backend.getLines(this.stats.id, topRow, count);
      rowLines = lines.map((_, index) => topRow + index);
    }
    const cursorLine = clamp(this.cursor.line, 0, this.stats.lines - 1);
    const cursorIndex = rowLines.indexOf(cursorLine);
    const cursorText = cursorIndex === -1 ? undefined : lines[cursorIndex];
    this.topLine = topRow;
    this.lines = lines;
    this.rowLines = rowLines;
    this.cursor = {
      line: cursorLine,
      column:
        cursorText === undefined
          ? this.cursor.column
          : clamp(this.cursor.column, 0, charLength(cursorText)),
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
  ): Promise<void> {
    const stats = normalizeStats(raw);
    this.stats = stats;
    this.docs = this.#docsFromBackend();
    if (stats.kind === "image") {
      this.outline = [];
      this.outlineSupported = false;
      this.diagnostics = [];
      this.lspStatus = null;
      this.lines = [];
      this.rowLines = [];
      this.imageData = this.#imageCache.get(stats.id) ?? null;
      this.imageError = "";
      if (!this.imageData) {
        try {
          const data = await this.#backend.imageData(stats.id);
          this.#imageCache.set(stats.id, data);
          if (this.stats?.id === stats.id) this.imageData = data;
        } catch (error) {
          if (this.stats?.id === stats.id) {
            this.imageError = String(error).replace(/^Error:\s*/, "");
          }
        }
      }
      return;
    }
    this.imageData = null;
    this.imageError = "";
    if (options.outline) {
      await this.#refreshOutline(stats);
    } else if (this.rightOpen) {
      /* Outline entries must not keep pre-edit line numbers;
       * refresh shortly after typing pauses. */
      if (this.#outlineTimer) clearTimeout(this.#outlineTimer);
      this.#outlineTimer = setTimeout(() => {
        this.#outlineTimer = null;
        if (this.stats) void this.#refreshOutline(this.stats);
      }, 300);
    }
    await this.#refresh();
    if (!stats.path || !isSettingsPath(stats.path)) {
      this.diagnostics = [];
    }
    if (stats.path && this.#listeners.size > 0) {
      const text = isSettingsPath(stats.path)
        ? (await this.#backend.getLines(stats.id, 0, stats.lines)).join("\n")
        : null;
      this.#listeners.emit(stats.path, text);
    }
  }

  #resetDocumentView(): void {
    this.cursor = { line: 0, column: 0 };
    this.anchor = null;
    this.selecting = false;
    this.topLine = 0;
    this.matches = [];
    this.matchQuery = "";
    this.currentMatch = -1;
    this.diagnostics = [];
    this.lspStatus = null;
    this.completion = null;
    this.hover = null;
    this.filterOpen = false;
    this.filterQuery = "";
    this.filterTotal = null;
    this.rowLines = [];
    this.imageData = null;
    this.imageError = "";
    this.findOpen = false;
    this.findReplaceOpen = false;
    this.#stopFollowTail();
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

  setViewportLines(count: number): void {
    const bounded = windowLines(count);
    if (count > 0 && bounded !== this.viewportLines) {
      this.viewportLines = bounded;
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

  #saveViewState(): void {
    if (!this.stats) return;
    this.#viewStates.set(this.stats.id, {
      cursor: { ...this.cursor },
      topLine: this.topLine,
    });
  }

  /** Switches the view to a document the backend already opened,
   * restoring its cursor and scroll from the last visit. */
  async #switchTo(raw: Stats): Promise<void> {
    if (this.stats && this.stats.id !== raw.id) this.#saveViewState();
    this.#resetDocumentView();
    const saved = this.#viewStates.get(raw.id);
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

  openPath(path: string): Promise<void> {
    return this.#enqueue(async () => {
      await this.#switchTo(await this.#backend.open(path));
    });
  }

  newDocument(): Promise<void> {
    return this.#enqueue(async () => {
      await this.#switchTo(await this.#backend.newDocument());
    });
  }

  /** Native open-file dialog (file input in the preview). */
  openFile(): Promise<void> {
    return this.#enqueue(async () => {
      const stats = await this.#backend.pickOpenFile();
      if (stats) await this.#switchTo(stats);
    });
  }

  #adoptWorkspace(listing: DirectoryListing): void {
    this.searchScope = null;
    this.searchResult = null;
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
    return this.#enqueue(async () => {
      const listing = await this.#backend.pickOpenDirectory();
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
    this.expandedDirectories = this.workspacePath
      ? [this.workspacePath]
      : [];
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
    if (this.workspacePath) {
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
    if (this.workspacePath) paths.add(this.workspacePath);
    for (const path of paths) {
      await this.#refreshListing(path).catch(() => undefined);
    }
  }

  async #afterPathChange(from: string, to: string): Promise<void> {
    this.#rewriteTreePaths(from, to);
    this.#syncDocs();
    if (
      this.stats?.path &&
      (this.stats.path === from ||
        this.stats.path.startsWith(`${from}/`) ||
        this.stats.path.startsWith(`${from}\\`))
    ) {
      await this.#applyStats(await this.#backend.activate(this.stats.id));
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
      const activeId = this.stats?.id;
      const activeIndex = this.docs.findIndex((doc) => doc.id === activeId);
      await this.#backend.deleteEntries(paths);
      this.#syncDocs();
      this.selectedPaths = this.selectedPaths.filter(
        (path) => !paths.some((target) => path.startsWith(target)),
      );
      if (
        this.workspacePath &&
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
      if (activeId !== undefined && !this.docs.some((doc) => doc.id === activeId)) {
        const neighbor =
          this.docs[
            Math.min(Math.max(activeIndex, 0), this.docs.length - 1)
          ];
        if (neighbor) {
          this.stats = null;
          await this.#switchTo(await this.#backend.activate(neighbor.id));
        } else {
          this.#clearDocument();
        }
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
      relative && this.workspacePath && path.startsWith(this.workspacePath)
        ? path.slice(this.workspacePath.length).replace(/^[\\/]/, "")
        : path;
    return navigator.clipboard
      .writeText(text)
      .then(() => this.notify(relative ? "Relative path copied" : "Path copied"))
      .catch((error: unknown) => {
        this.#setMessage(String(error), true);
      });
  }

  reorderTabs(ids: number[]): Promise<void> {
    return this.#enqueue(async () => {
      this.docs = (await this.#backend.reorderDocuments(ids)).map((doc) => ({
        ...doc,
      }));
    });
  }

  closeOthers(id: number): Promise<void> {
    return this.#enqueue(async () => {
      for (const doc of [...this.docs]) {
        if (doc.id !== id && !doc.dirty) await this.#closeNow(doc.id, false);
      }
      const dirty = this.docs.filter((doc) => doc.id !== id && doc.dirty);
      if (dirty.length > 0) {
        this.notify(
          `${dirty.length} unsaved tab${dirty.length === 1 ? "" : "s"} kept open`,
        );
      }
    });
  }

  closeSaved(): Promise<void> {
    return this.#enqueue(async () => {
      for (const doc of [...this.docs]) {
        if (!doc.dirty) await this.#closeNow(doc.id, false);
      }
    });
  }

  /** OS-dropped paths on the desktop: folders become the
   * workspace, files open. */
  openDroppedPaths(paths: string[]): Promise<void> {
    return this.#enqueue(async () => {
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

  /** Browser-dropped files in the preview. */
  importDroppedFiles(
    directory: string | null,
    files: { path: string; file: File }[],
  ): Promise<void> {
    return this.#enqueue(async () => {
      const opened = await this.#backend.importFiles(directory, files);
      this.#syncDocs();
      const last = opened[opened.length - 1];
      if (last) await this.#switchTo(last);
      await this.#refreshExpanded();
    });
  }

  activateTab(id: number): Promise<void> {
    return this.#enqueue(async () => {
      if (this.stats && this.stats.id === id) return;
      await this.#switchTo(await this.#backend.activate(id));
    });
  }

  /** Closes a tab. A dirty document asks first: Save, Don't Save,
   * or Cancel, through `pendingClose`. */
  closeDocument(id: number): Promise<void> {
    return this.#enqueue(async () => {
      const doc = this.docs.find((entry) => entry.id === id);
      if (!doc) return;
      if (doc.dirty) {
        this.pendingClose = { id: doc.id, name: doc.name };
        return;
      }
      await this.#closeNow(id, false);
    });
  }

  closeActiveTab(): Promise<void> {
    return this.stats ? this.closeDocument(this.stats.id) : Promise.resolve();
  }

  confirmClose(action: "save" | "discard" | "cancel"): Promise<void> {
    const pending = this.pendingClose;
    this.pendingClose = null;
    if (!pending || action === "cancel") return Promise.resolve();
    return this.#enqueue(async () => {
      if (action === "discard") {
        await this.#closeNow(pending.id, true);
        return;
      }
      const doc = this.docs.find((entry) => entry.id === pending.id);
      if (doc && doc.path === null) {
        /* Untitled: saving means choosing a path first, then the
         * close completes. Cancelling the picker cancels both. */
        await this.#saveAsLocked(pending.id, true);
        return;
      }
      await this.#backend.save(pending.id);
      await this.#closeNow(pending.id, false);
    });
  }

  async #closeNow(id: number, discard: boolean): Promise<void> {
    this.#imageCache.delete(id);
    const wasActive = Boolean(this.stats && this.stats.id === id);
    const index = this.docs.findIndex((entry) => entry.id === id);
    this.#viewStates.delete(id);
    this.docs = (await this.#backend.close(id, discard)).map((doc) => ({
      ...doc,
    }));
    if (!wasActive) return;
    const neighbor =
      this.docs[Math.min(Math.max(index, 0), this.docs.length - 1)];
    if (neighbor) {
      this.stats = null;
      await this.#switchTo(await this.#backend.activate(neighbor.id));
    } else {
      this.#clearDocument();
    }
  }

  #clearDocument(): void {
    this.stats = null;
    this.imageData = null;
    this.imageError = "";
    this.diagnostics = [];
    this.lines = [];
    this.docs = this.#docsFromBackend();
    this.outline = [];
    this.anchor = null;
    this.selecting = false;
    this.filterOpen = false;
    this.filterTotal = null;
    this.rowLines = [];
    this.#stopFollowTail();
  }

  save(): Promise<void> {
    return this.#enqueue(async () => {
      if (!this.stats || this.isImage) return;
      if (this.stats.path === null) {
        await this.#saveAsLocked(this.stats.id, false);
        return;
      }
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
      if (this.stats && this.stats.id === id) {
        await this.#applyStats(stats);
      }
    });
  }

  saveAs(): Promise<void> {
    return this.#enqueue(async () => {
      if (this.stats && !this.isImage) {
        await this.#saveAsLocked(this.stats.id, false);
      }
    });
  }

  async #saveAsLocked(id: number, closeAfter: boolean): Promise<void> {
    const doc = this.docs.find((entry) => entry.id === id);
    if (!doc) return;
    const path = await this.#backend.pickSaveFile(doc.name);
    if (path === null) {
      if (this.#backend.kind === "memory") {
        /* No native dialog in the preview: ask for a name in the
         * page, then download the file under it. */
        this.saveAsPrompt = { id, name: doc.name, closeAfter };
      }
      return;
    }
    await this.#finishSaveAs(id, path, closeAfter);
  }

  confirmSaveAs(name: string): Promise<void> {
    const prompt = this.saveAsPrompt;
    const trimmed = name.trim();
    if (!prompt || !trimmed) return Promise.resolve();
    this.saveAsPrompt = null;
    return this.#enqueue(async () => {
      await this.#finishSaveAs(prompt.id, trimmed, prompt.closeAfter);
      await this.#download(prompt.id);
    });
  }

  cancelSaveAs(): void {
    this.saveAsPrompt = null;
  }

  async #finishSaveAs(
    id: number,
    path: string,
    closeAfter: boolean,
  ): Promise<void> {
    const stats = await this.#backend.saveAs(id, path);
    this.docs = this.#docsFromBackend();
    if (this.stats && this.stats.id === id) {
      this.#setMessage("");
      await this.#applyStats(stats, { outline: true });
    }
    /* A save-as into the workspace tree appears in Files
     * without reopening the directory: refresh every ancestor
     * listing up to the workspace root and expand the chain,
     * so a file created in a collapsed folder is visible, not
     * merely present on disk. */
    /* The backend may resolve the chosen name against the
     * workspace (the preview does), so trust the saved path. */
    const savedPath = stats.path ?? path;
    if (this.workspacePath && savedPath.startsWith(this.workspacePath)) {
      const separator = savedPath.includes("\\") ? "\\" : "/";
      const ancestors: string[] = [];
      let parent = savedPath.slice(0, savedPath.lastIndexOf(separator));
      while (parent.length >= this.workspacePath.length) {
        ancestors.unshift(parent);
        if (parent === this.workspacePath) break;
        parent = parent.slice(0, parent.lastIndexOf(separator));
      }
      for (const ancestor of ancestors) {
        await this.#refreshListing(ancestor).catch(() => undefined);
      }
      this.expandedDirectories = [
        ...new Set([...this.expandedDirectories, ...ancestors]),
      ];
    }
    if (closeAfter) await this.#closeNow(id, false);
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
      if (this.stats && this.stats.id === targetId) {
        await this.#applyStats(stats, { outline: true });
      } else if (stats.path && this.#listeners.size > 0) {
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
      if (this.isImage) return;
      if (!this.stats) return;
      if (deltaLines < 0) this.#stopFollowTail();
      this.topLine = clamp(
        this.topLine + deltaLines,
        0,
        Math.max(0, this.viewRows - 1),
      );
      await this.#refresh("scroll");
    });
  }

  scrollTo(topLine: number): Promise<void> {
    return this.#enqueue(async () => {
      if (this.isImage) return;
      if (topLine < this.viewRows - this.viewportLines) {
        this.#stopFollowTail();
      }
      this.topLine = topLine;
      await this.#refresh("scroll");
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

  #tailTimer: ReturnType<typeof setInterval> | null = null;
  #tailPollQueued = false;

  #stopFollowTail(): void {
    this.followTail = false;
    if (this.#tailTimer) clearInterval(this.#tailTimer);
    this.#tailTimer = null;
  }

  toggleFollowTail(): void {
    if (this.isImage) return;
    if (this.followTail) {
      this.#stopFollowTail();
      return;
    }
    if (!this.stats) return;
    if (this.backendKind !== "tauri" || this.stats.path === null) {
      this.#setMessage("Follow tail needs a file on disk");
      return;
    }
    if (this.stats.dirty) {
      this.#setMessage("Save before following the tail");
      return;
    }
    if (this.stats.encoding !== "UTF-8") {
      this.#setMessage("Follow tail needs plain UTF-8");
      return;
    }
    this.followTail = true;
    this.#tailTimer = setInterval(() => {
      if (this.#tailPollQueued || document.hidden) return;
      this.#tailPollQueued = true;
      void this.#enqueue(async () => {
        this.#tailPollQueued = false;
        await this.#pollTailLocked();
      });
    }, 750);
    void this.#enqueue(async () => {
      await this.#pollTailLocked(true);
    });
  }

  async #pollTailLocked(pin = false): Promise<void> {
    if (!this.stats || !this.followTail) return;
    const id = this.stats.id;
    const wasAtLastLine = this.cursor.line >= this.stats.lines - 1;
    const result = await this.#backend.pollTail(id);
    if (!this.stats || this.stats.id !== id) return;
    if (result.outcome === "unchanged" && !pin) return;
    if (result.outcome === "changed") {
      this.#stopFollowTail();
      this.#setMessage(
        "File changed on disk in a way that is not an append; reopen to continue",
        true,
      );
      return;
    }
    this.stats = normalizeStats(result.stats);
    this.docs = this.#docsFromBackend();
    if (result.filterTotal !== null) this.filterTotal = result.filterTotal;
    if (wasAtLastLine) {
      this.cursor = { line: this.stats.lines - 1, column: 0 };
    }
    this.topLine = Math.max(0, this.viewRows - this.viewportLines);
    await this.#refresh("scroll");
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
    if (!root || !query) {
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
    this.searchScope = null;
    void this.runFolderSearch();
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
      if (document.hidden || !this.stats?.path || this.isImage) return;
      if (isSettingsPath(this.stats.path)) return;
      const id = this.stats.id;
      void (async () => {
        try {
          const [status, diagnostics] = await Promise.all([
            this.#backend.lspStatus(id),
            this.#backend.lspDiagnostics(id),
          ]);
          if (!this.stats || this.stats.id !== id) return;
          this.lspStatus = status.state === "unsupported" ? null : status;
          this.diagnostics = diagnostics.map((diagnostic) => ({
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
