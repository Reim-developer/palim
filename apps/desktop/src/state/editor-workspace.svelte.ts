/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type {
  DirectoryEntry,
  DirectoryListing,
} from "@palim/editor-core";
import type { EditorChrome } from "@/state/editor-chrome.svelte";
import type { EditorDocuments } from "@/state/editor-documents.svelte";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { PaneView } from "@/state/pane.svelte";

/* The workspace directory and the Files tree: listings,
 * expansion, selection, clipboard, and entry operations
 * (create, rename, move, copy, delete, dropped paths). Path
 * changes rewrite tree state and refresh panes showing moved
 * documents. */
interface EditorWorkspaceDeps {
  session: EditorSession;
  groups: EditorGroups;
  chrome: EditorChrome;
  search: EditorSearch;
  documents: EditorDocuments;
}

export class EditorWorkspace {
  #deps: EditorWorkspaceDeps;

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
  /** Tree selection (paths), VS Code style multi-select. */
  selectedPaths = $state<string[]>([]);
  /** Cut/copy clipboard for tree entries. */
  fileClipboard = $state<{ paths: string[]; cut: boolean } | null>(null);
  /** Delete awaiting confirmation because open documents under
   * it have unsaved edits. */
  pendingDelete = $state<{ paths: string[]; dirtyNames: string[] } | null>(
    null,
  );

  constructor(deps: EditorWorkspaceDeps) {
    this.#deps = deps;
  }

  get #chrome() {
    return this.#deps.chrome;
  }

  get #documents() {
    return this.#deps.documents;
  }

  get #groups() {
    return this.#deps.groups;
  }

  get #search() {
    return this.#deps.search;
  }

  get #session() {
    return this.#deps.session;
  }

  get #pane(): PaneView {
    return this.#groups.pane;
  }

  adoptWorkspace(listing: DirectoryListing): void {
    this.#search.reset();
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
    const picked = this.#session.backend.pickOpenDirectory();
    return this.#session.enqueue(async () => {
      const listing = await picked;
      if (!listing) return;
      this.adoptWorkspace(listing);
      this.#chrome.revealFiles();
      this.#session.emitWorkspaceOpened(listing.path);
      await this.#session.refresh();
    });
  }

  /** Expands or collapses one tree directory, listing it on
   * first expansion only. */
  toggleDirectory(path: string): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.expandedDirectories.includes(path)) {
        this.expandedDirectories = this.expandedDirectories.filter(
          (entry) => entry !== path,
        );
        return;
      }
      this.expandedDirectories = [...this.expandedDirectories, path];
      if (!this.directoryEntries[path]) {
        await this.refreshListing(path);
      }
    });
  }

  async refreshListing(path: string): Promise<void> {
    const listing = await this.#session.backend.listDirectory(path);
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
    return this.#session.enqueue(async () => {
      for (const path of this.expandedDirectories) {
        await this.refreshListing(path);
      }
    });
  }

  /** Tree entry activation: directories expand, files open. */
  openEntry(entry: DirectoryEntry): Promise<void> {
    return entry.isDirectory
      ? this.toggleDirectory(entry.path)
      : this.#documents.openPath(entry.path);
  }

  /** Expands directories (a save-as ancestor chain) without
   * listing them; callers refresh the listings. */
  expandDirectories(paths: string[]): void {
    this.expandedDirectories = [
      ...new Set([...this.expandedDirectories, ...paths]),
    ];
  }

  collapseAll(): void {
    /* An unnamed workspace has the empty path; it is still
     * open, and its root stays expanded. */
    this.expandedDirectories =
      this.workspacePath !== null ? [this.workspacePath] : [];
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
      await this.refreshListing(path).catch(() => undefined);
    }
  }

  async #afterPathChange(from: string, to: string): Promise<void> {
    this.#rewriteTreePaths(from, to);
    this.#session.syncDocs();
    const moved = new Set<number>();
    for (const group of this.#groups.groups) {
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
      /* Only a pane actually showing the document takes its
       * stats; a group whose active tab is another document
       * must not be switched by a rename. */
      const showing = this.#groups.groups.find(
        (group) => group.pane.stats?.id === id,
      );
      if (showing) {
        await this.#session.applyStats(
          await this.#session.backend.activate(id),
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
    return this.#session.enqueue(async () => {
      const path = await this.#session.backend.createEntry(parent, name, isDirectory);
      if (!this.expandedDirectories.includes(parent)) {
        this.expandedDirectories = [...this.expandedDirectories, parent];
      }
      await this.#refreshExpanded();
      this.selectedPaths = [path];
      if (!isDirectory) {
        await this.#documents.switchToLocked(await this.#session.backend.open(path));
      }
    });
  }

  renameEntry(path: string, newName: string): Promise<void> {
    return this.#session.enqueue(async () => {
      const target = await this.#session.backend.renameEntry(path, newName);
      await this.#afterPathChange(path, target);
      this.selectedPaths = [target];
    });
  }

  transferEntries(
    paths: string[],
    destinationDirectory: string,
    copy: boolean,
  ): Promise<void> {
    return this.#session.enqueue(async () => {
      for (const path of paths) {
        const target = await this.#session.backend.transferEntry(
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
    const dirtyNames = this.#session.docs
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
    return this.#session.enqueue(async () => {
      const before = new Set(this.#session.docs.map((doc) => doc.id));
      await this.#session.backend.deleteEntries(paths);
      this.#session.syncDocs();
      const removed = new Set(
        [...before].filter((id) => !this.#session.docs.some((doc) => doc.id === id)),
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
      for (const id of removed) this.#session.forgetImage(id);
      for (const group of [...this.#groups.groups]) {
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
            await this.#groups.loadGroupTab(group, neighbor);
          } else {
            group.activeId = null;
            this.#groups.clearPane(group.pane);
          }
        }
      }
      this.#groups.touchGroups();
      for (const group of [...this.#groups.groups]) {
        if (group.tabIds.length === 0 && this.#groups.groups.length > 1) {
          await this.#groups.removeGroupLocked(group.id);
        }
      }
      if (!this.#pane.stats) {
        this.#session.clearOutline();
      }
      await this.#refreshExpanded();
    });
  }

  revealEntry(path: string): Promise<void> {
    return this.#session.enqueue(async () => {
      await this.#session.backend.revealEntry(path);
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
      .then(() =>
        this.#session.notify(
          relative ? "Relative path copied" : "Path copied",
        ),
      )
      .catch((error: unknown) => {
        this.#session.setMessage(String(error), true);
      });
  }

  /** OS-dropped paths on the desktop: folders become the
   * workspace, files open in the group they were dropped on. */
  openDroppedPaths(paths: string[], groupId?: number): Promise<void> {
    return this.#session.enqueue(async () => {
      if (groupId !== undefined) await this.#groups.focusGroupLocked(groupId);
      for (const path of paths) {
        const listing = await this.#session.backend
          .listDirectory(path)
          .catch(() => null);
        if (listing) {
          this.adoptWorkspace(listing);
          this.#chrome.revealFiles();
          this.#session.emitWorkspaceOpened(listing.path);
        } else {
          await this.#documents.switchToLocked(await this.#session.backend.open(path));
        }
      }
      await this.#session.refresh();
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
    return this.#session.enqueue(async () => {
      if (groupId !== undefined) await this.#groups.focusGroupLocked(groupId);
      const { opened, workspace } = await this.#session.backend.importFiles(
        directory,
        dropped.files,
        dropped.directories,
      );
      if (workspace) {
        this.adoptWorkspace(workspace);
        this.#chrome.revealFiles();
        this.#session.emitWorkspaceOpened(workspace.path);
      }
      this.#session.syncDocs();
      for (const stats of opened) {
        this.#groups.adoptTab(this.#groups.activeGroup, stats.id);
      }
      const last = opened[opened.length - 1];
      if (last) await this.#documents.switchToLocked(last);
      await this.#refreshExpanded();
    });
  }
}
