/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { FolderMatch, FolderSearchResult } from "@palim/editor-core";
import { normalizeStats } from "@/lib/backend";
import { charLength, clamp } from "@/lib/format";
import type { EditorChrome } from "@/state/editor-chrome.svelte";
import type { EditorDocuments } from "@/state/editor-documents.svelte";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { EditorWorkspace } from "@/state/editor-workspace.svelte";
import type { PaneView } from "@/state/pane.svelte";

/* Finding text three ways: the in-editor find bar, the log
 * filter with tail following, and search in folder. Find and
 * filter state lives on the pane (per group); folder-search
 * state lives here. Edits invalidate find results, because
 * stale highlights would point at the wrong text. */
interface EditorSearchDeps {
  session: EditorSession;
  groups: EditorGroups;
  chrome: EditorChrome;
  documents: () => EditorDocuments;
  workspace: () => EditorWorkspace;
}

export class EditorSearch {
  #deps: EditorSearchDeps;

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

  #findTimer: ReturnType<typeof setTimeout> | null = null;
  #tailTimers = new Map<PaneView, ReturnType<typeof setInterval>>();
  #tailPollQueued = new Set<PaneView>();
  #searchGeneration = 0;
  #searchTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(deps: EditorSearchDeps) {
    this.#deps = deps;
  }

  get #chrome() {
    return this.#deps.chrome;
  }

  get #documents() {
    return this.#deps.documents();
  }

  get #groups() {
    return this.#deps.groups;
  }

  get #session() {
    return this.#deps.session;
  }

  get #workspace() {
    return this.#deps.workspace();
  }

  get #pane(): PaneView {
    return this.#groups.pane;
  }

  /** A new workspace starts with no scope and no results. */
  reset(): void {
    this.searchScope = null;
    this.searchResult = null;
    this.searchScopeOptions = [];
  }

  /** Filtered view is read-only: editing a row whose neighbours
   * are hidden would mislead. Returns true when blocked. */
  blockedByFilter(): boolean {
    if (!this.#pane.filtered) return false;
    this.#session.setMessage("Clear the filter to edit");
    return true;
  }

  /* Edits move match positions; stale highlights would point at
   * the wrong text, so find results clear on mutation. */
  invalidateFind(): void {
    this.#pane.matches = [];
    this.#pane.currentMatch = -1;
    /* The find bar stays live across edits: re-run shortly
     * after typing pauses instead of showing stale matches. */
    if (this.#pane.findOpen && this.#pane.findQuery) {
      if (this.#findTimer) clearTimeout(this.#findTimer);
      this.#findTimer = setTimeout(() => {
        this.#findTimer = null;
        void this.runFind(this.#pane.findQuery);
      }, 250);
    }
  }

  openFilter(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      this.#pane.filterOpen = true;
      if (this.#pane.filterQuery) await this.#applyFilterLocked(this.#pane.filterQuery);
    });
  }

  async #applyFilterLocked(query: string): Promise<void> {
    if (!this.#pane.stats) return;
    this.#pane.filterQuery = query;
    if (!query) {
      await this.clearFilterLocked();
      return;
    }
    const { total } = await this.#session.backend.setFilter(this.#pane.stats.id, query);
    this.#pane.filterTotal = total;
    this.#pane.topLine = 0;
    const rows = await this.#session.backend.getFilteredLines(
      this.#pane.stats.id,
      0,
      1,
    );
    if (rows[0]) {
      this.#pane.cursor = { line: rows[0].line, column: 0 };
      this.#pane.anchor = null;
      this.#pane.selecting = false;
    }
    await this.#session.refresh("scroll");
  }

  applyFilter(query: string): Promise<void> {
    return this.#session.enqueue(() => this.#applyFilterLocked(query));
  }

  async clearFilterLocked(): Promise<void> {
    if (this.#pane.stats) {
      await this.#session.backend
        .setFilter(this.#pane.stats.id, null)
        .catch(() => undefined);
    }
    this.#pane.filterTotal = null;
    this.#pane.topLine = clamp(
      this.#pane.cursor.line - Math.floor(this.#pane.viewportLines / 3),
      0,
      Math.max(0, (this.#pane.stats?.lines ?? 1) - 1),
    );
  }

  closeFilter(): Promise<void> {
    return this.#session.enqueue(async () => {
      this.#pane.filterOpen = false;
      await this.clearFilterLocked();
      await this.#session.refresh("scroll");
    });
  }

  stopFollowTail(pane: PaneView = this.#pane): void {
    pane.followTail = false;
    const timer = this.#tailTimers.get(pane);
    if (timer) clearInterval(timer);
    this.#tailTimers.delete(pane);
  }

  toggleFollowTail(): void {
    if (this.#pane.isImage) return;
    const pane = this.#pane;
    if (pane.followTail) {
      this.stopFollowTail(pane);
      return;
    }
    if (!pane.stats) return;
    if (this.#session.backendKind !== "tauri" || pane.stats.path === null) {
      this.#session.setMessage("Follow tail needs a file on disk");
      return;
    }
    if (pane.stats.dirty) {
      this.#session.setMessage("Save before following the tail");
      return;
    }
    if (pane.stats.encoding !== "UTF-8") {
      this.#session.setMessage("Follow tail needs plain UTF-8");
      return;
    }
    pane.followTail = true;
    const timer = setInterval(() => {
      if (this.#tailPollQueued.has(pane) || document.hidden) return;
      this.#tailPollQueued.add(pane);
      void this.#session.enqueue(async () => {
        this.#tailPollQueued.delete(pane);
        await this.#pollTailLocked(pane);
      });
    }, 750);
    this.#tailTimers.set(pane, timer);
    void this.#session.enqueue(async () => {
      await this.#pollTailLocked(pane, true);
    });
  }

  async #pollTailLocked(pane: PaneView, pin = false): Promise<void> {
    if (!pane.stats || !pane.followTail) return;
    const id = pane.stats.id;
    const wasAtLastLine = pane.cursor.line >= pane.stats.lines - 1;
    const result = await this.#session.backend.pollTail(id);
    if (!pane.stats || pane.stats.id !== id) return;
    if (result.outcome === "unchanged" && !pin) return;
    if (result.outcome === "changed") {
      this.stopFollowTail(pane);
      this.#session.setMessage(
        "File changed on disk in a way that is not an append; reopen to continue",
        true,
      );
      return;
    }
    pane.stats = normalizeStats(result.stats);
    this.#session.syncDocs();
    if (result.filterTotal !== null) pane.filterTotal = result.filterTotal;
    if (wasAtLastLine) {
      pane.cursor = { line: pane.stats.lines - 1, column: 0 };
    }
    pane.topLine = Math.max(0, pane.viewRows - pane.viewportLines);
    await this.#session.refresh("scroll", pane);
    await this.#session.syncOtherPanes(pane.stats, pane);
  }

  /** Opens the Search panel. A scope path limits the search
   * to that folder; null searches the workspace; omitting it
   * keeps the current scope. A single-line selection becomes
   * the query. */
  openSearch(scope?: string | null): Promise<void> {
    this.#chrome.focusMode = false;
    if (scope !== undefined) this.searchScope = scope;
    this.#chrome.showPanel("search");
    void this.refreshSearchScopes();
    return this.#session.enqueue(async () => {
      const selected = await this.#session.selectedText();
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
    const root = this.searchScope ?? this.#workspace.workspacePath;
    const query = this.searchQuery;
    if (root === null || !query) {
      this.searchResult = null;
      this.searchBusy = false;
      return;
    }
    const generation = ++this.#searchGeneration;
    this.searchBusy = true;
    try {
      const result = await this.#session.backend.searchFolder(root, query, {
        caseSensitive: this.searchCaseSensitive,
        wholeWord: this.searchWholeWord,
      });
      if (generation !== this.#searchGeneration) return;
      this.searchResult = result;
    } catch (error) {
      if (generation !== this.#searchGeneration) return;
      this.searchResult = null;
      this.#session.setMessage(String(error), true);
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
    const root = this.#workspace.workspacePath;
    if (root === null) {
      this.searchScopeOptions = [];
      return;
    }
    const found: string[] = [];
    const queue = [root];
    while (queue.length > 0 && found.length < 500) {
      const directory = queue.shift() as string;
      const listing = await this.#session.backend
        .listDirectory(directory)
        .catch(() => null);
      if (!listing) continue;
      for (const entry of listing.entries) {
        if (!entry.isDirectory || entry.name === ".git") continue;
        found.push(entry.path);
        queue.push(entry.path);
      }
    }
    if (this.#workspace.workspacePath !== root) return;
    found.sort((a, b) => a.localeCompare(b));
    this.searchScopeOptions = found;
  }

  /** Opens a search match and selects it in the editor. */
  openSearchMatch(match: FolderMatch): Promise<void> {
    return this.#session.enqueue(async () => {
      const raw = await this.#session.backend.open(match.path);
      await this.#documents.switchToLocked(raw);
      this.#pane.anchor = { line: match.line, column: match.column };
      this.#pane.cursor = { line: match.line, column: match.endColumn };
      this.#pane.selecting = false;
      await this.#session.refresh("recenter");
    });
  }

  /** Opens the in-editor find bar. A single-line selection
   * becomes the query; an explicit query wins over both. */
  openFind(options: { replace?: boolean; query?: string } = {}): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      this.#pane.findOpen = true;
      if (options.replace) this.#pane.findReplaceOpen = true;
      let query = options.query;
      if (query === undefined) {
        const selected = await this.#session.selectedText();
        if (selected && !selected.includes("\n")) query = selected;
      }
      if (query !== undefined) this.#pane.findQuery = query;
      if (this.#pane.findQuery) await this.#runFindLocked(this.#pane.findQuery, true);
    });
  }

  closeFind(): void {
    this.#pane.findOpen = false;
    this.#pane.findReplaceOpen = false;
    this.#pane.matches = [];
    this.#pane.matchQuery = "";
    this.#pane.currentMatch = -1;
  }

  async #runFindLocked(query: string, jump: boolean): Promise<void> {
    this.#pane.findQuery = query;
    if (!this.#pane.stats || this.#pane.isImage || !query) {
      this.#pane.matches = [];
      this.#pane.matchQuery = query;
      this.#pane.currentMatch = -1;
      return;
    }
    const { matches } = await this.#session.backend.find(this.#pane.stats.id, query);
    this.#pane.matches = matches;
    this.#pane.matchQuery = query;
    if (matches.length === 0) {
      this.#pane.currentMatch = -1;
      return;
    }
    const at = matches.findIndex(
      (match) =>
        match.line > this.#pane.cursor.line ||
        (match.line === this.#pane.cursor.line &&
          match.column >= this.#pane.cursor.column),
    );
    this.#pane.currentMatch = at === -1 ? 0 : at;
    if (jump) await this.#goToMatchLocked(this.#pane.currentMatch);
  }

  runFind(query: string, jump = false): Promise<void> {
    return this.#session.enqueue(() => this.#runFindLocked(query, jump));
  }

  async #goToMatchLocked(index: number): Promise<void> {
    const match = this.#pane.matches[index];
    if (!match) return;
    this.#pane.currentMatch = index;
    this.#pane.anchor = { line: match.line, column: match.column };
    this.#pane.cursor = {
      line: match.line,
      column: match.column + charLength(this.#pane.matchQuery),
    };
    this.#pane.selecting = false;
    await this.#session.refresh("recenter");
  }

  findStep(direction: 1 | -1): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      if (!this.#pane.findOpen || this.#pane.matches.length === 0) {
        this.#pane.findOpen = true;
        if (this.#pane.findQuery) await this.#runFindLocked(this.#pane.findQuery, true);
        return;
      }
      const next =
        (this.#pane.currentMatch + direction + this.#pane.matches.length) %
        this.#pane.matches.length;
      await this.#goToMatchLocked(next);
    });
  }

  replaceAll(query: string, replacement: string): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || !query || this.blockedByFilter()) return;
      const result = await this.#session.backend.replaceAll(
        this.#pane.stats.id,
        query,
        replacement,
      );
      await this.#session.applyStats(result.stats);
      this.#session.setMessage(
        result.replaced === 0
          ? "No matches to replace"
          : `Replaced ${result.replaced} occurrence${result.replaced === 1 ? "" : "s"} (one undo step)`,
      );
      await this.#runFindLocked(query, false);
    });
  }
}
