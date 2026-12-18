/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  applyLineEnding,
  encodeText,
} from "@palim/editor-core";
import type { Encoding, LineEnding, Stats } from "@palim/editor-core";
import { isSettingsPath } from "@palim/settings";
import { charLength } from "@/lib/format";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { EditorWorkspace } from "@/state/editor-workspace.svelte";
import type { EditorGroup, PaneView } from "@/state/pane.svelte";

/* Documents and tabs: opening, switching, closing (with the
 * dirty-document prompt sequence), saving, and whole-text
 * replacement. A document closes in the backend only when its
 * last tab closes. */
interface EditorDocumentsDeps {
  session: EditorSession;
  groups: EditorGroups;
  search: EditorSearch;
  workspace: () => EditorWorkspace;
}

export class EditorDocuments {
  #deps: EditorDocumentsDeps;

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

  constructor(deps: EditorDocumentsDeps) {
    this.#deps = deps;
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

  get #workspace() {
    return this.#deps.workspace();
  }

  get #pane(): PaneView {
    return this.#groups.pane;
  }

  /** Switches the focused group to a document the backend
   * already opened, restoring its cursor and scroll from the
   * last visit in this group. */
  async switchToLocked(raw: Stats): Promise<void> {
    const group = this.#groups.activeGroup;
    if (this.#pane.stats && this.#pane.stats.id !== raw.id) {
      this.#groups.saveViewState(group);
    }
    this.#groups.adoptTab(group, raw.id);
    this.#session.resetDocumentView();
    const saved = group.viewStates.get(raw.id);
    if (saved) {
      this.#pane.cursor = { ...saved.cursor };
      this.#pane.topLine = saved.topLine;
    }
    this.#session.setMessage("");
    if (raw.kind === "text") {
      await this.#session.backend.setFilter(raw.id, null).catch(() => undefined);
    }
    await this.#session.applyStats(raw, { outline: true });
  }

  /** Close editor group: its tabs close, prompting once per
   * dirty document that no other group shows. Documents shown
   * elsewhere only lose this group's tab. */
  closeGroup(groupId: number = this.#groups.activeGroupId): Promise<void> {
    return this.#session.enqueue(async () => {
      const group = this.#groups.groupById(groupId);
      if (!group) return;
      if (this.#groups.groups.length < 2) {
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
      await this.#groups.removeGroupLocked(groupId);
    });
  }

  openPath(path: string): Promise<void> {
    return this.#session.enqueue(async () => {
      const raw = await this.#session.backend.open(path);
      /* Already open in another group: focus that group instead
       * of duplicating the tab here, as VS Code does. */
      if (!this.#groups.activeGroup.tabIds.includes(raw.id)) {
        const showing = this.#groups.groupsShowing(raw.id)[0];
        if (showing) {
          await this.#groups.focusGroupLocked(showing.id);
          if (showing.activeId !== raw.id) {
            await this.switchToLocked(raw);
          }
          return;
        }
      }
      await this.switchToLocked(raw);
    });
  }

  newDocument(): Promise<void> {
    return this.#session.enqueue(async () => {
      await this.switchToLocked(await this.#session.backend.newDocument());
    });
  }

  /** Native open-file dialog (file input in the preview). The
   * picker runs outside the operation queue, synchronously in
   * the caller's gesture: a picker held in the queue loses the
   * browser's transient activation, and a dismissed picker
   * would block every operation behind it. */
  openFile(): Promise<void> {
    const picked = this.#session.backend.pickOpenFile();
    return this.#session.enqueue(async () => {
      const stats = await picked;
      if (stats) await this.switchToLocked(stats);
    });
  }

  /** Close other tabs in a group. Dirty documents shown only
   * here stay; dirty documents shown in another group only
   * lose this group's tab. */
  closeOthers(id: number, groupId: number = this.#groups.activeGroupId): Promise<void> {
    return this.#session.enqueue(async () => {
      const group = this.#groups.groupById(groupId);
      if (!group) return;
      let kept = 0;
      for (const tabId of [...group.tabIds]) {
        if (tabId === id) continue;
        const doc = this.#session.docs.find((entry) => entry.id === tabId);
        if (doc?.dirty && this.#groups.groupsShowing(tabId).length < 2) {
          kept += 1;
          continue;
        }
        await this.#closeTabLocked(tabId, group.id);
      }
      if (kept > 0) {
        this.#session.notify(
          `${kept} unsaved tab${kept === 1 ? "" : "s"} kept open`,
        );
      }
    });
  }

  /** Close saved tabs in a group. */
  closeSaved(groupId: number = this.#groups.activeGroupId): Promise<void> {
    return this.#session.enqueue(async () => {
      const group = this.#groups.groupById(groupId);
      if (!group) return;
      for (const tabId of [...group.tabIds]) {
        const doc = this.#session.docs.find((entry) => entry.id === tabId);
        if (doc && !doc.dirty) await this.#closeTabLocked(tabId, group.id);
      }
    });
  }

  /** Activates a tab, focusing its group. Without a group, the
   * first group showing the document takes focus. */
  activateTab(id: number, groupId?: number): Promise<void> {
    return this.#session.enqueue(async () => {
      const group =
        (groupId === undefined ? undefined : this.#groups.groupById(groupId)) ??
        this.#groups.groupsShowing(id)[0] ??
        this.#groups.activeGroup;
      await this.#groups.focusGroupLocked(group.id);
      if (group.activeId === id && group.pane.stats?.id === id) return;
      await this.switchToLocked(await this.#session.backend.activate(id));
    });
  }

  /** Closes a tab in a group. The document itself closes only
   * when no group shows it; a dirty document then asks first:
   * Save, Don't Save, or Cancel, through `pendingClose`. */
  closeDocument(
    id: number,
    groupId: number = this.#groups.activeGroupId,
  ): Promise<void> {
    return this.#session.enqueue(async () => {
      await this.#closeTabLocked(id, groupId);
    });
  }

  async #closeTabLocked(id: number, groupId: number): Promise<void> {
    const group = this.#groups.groupById(groupId);
    const doc = this.#session.docs.find((entry) => entry.id === id);
    if (!group || !doc || !group.tabIds.includes(id)) return;
    if (this.#groups.groupsShowing(id).length > 1) {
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
        if (group.id === this.#groups.activeGroupId) {
          group.pane.stats = null;
          await this.switchToLocked(await this.#session.backend.activate(neighbor));
        } else {
          await this.#groups.loadGroupTab(group, neighbor);
        }
      } else {
        group.activeId = null;
        this.#groups.clearPane(group.pane);
        if (group.id === this.#groups.activeGroupId) {
          this.#session.clearOutline();
        }
      }
    }
    this.#groups.touchGroups();
    if (group.tabIds.length === 0 && this.#groups.groups.length > 1) {
      await this.#groups.removeGroupLocked(group.id);
    }
  }

  closeActiveTab(): Promise<void> {
    if (this.#pane.stats) return this.closeDocument(this.#pane.stats.id);
    /* Ctrl+W on an empty group closes the group. */
    return this.#groups.groups.length > 1
      ? this.closeGroup(this.#groups.activeGroupId)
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
    const doc = this.#session.docs.find((entry) => entry.id === pending.id);
    const picked =
      action === "save" && doc && doc.path === null
        ? this.#pickSavePath(pending.id)
        : null;
    return this.#session.enqueue(async () => {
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
        await this.#session.backend.save(pending.id);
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
      const group = this.#groups.groupById(groupId);
      if (group && group.tabIds.length === 0) {
        await this.#groups.removeGroupLocked(groupId);
      }
    }
  }

  /** Applies stats to a pane actually showing the document
   * (applyStats syncs the other panes showing it). A group
   * that merely holds the tab while its active tab is another
   * document must not take the stats: its pane would then
   * edit a document its tab row does not name. With no pane
   * showing it, only the document list syncs. */
  async #applyStatsToShowingPane(
    stats: Stats,
    options: { outline?: boolean } = {},
  ): Promise<void> {
    const group = this.#groups.groups.find(
      (entry) => entry.pane.stats?.id === stats.id,
    );
    if (group) await this.#session.applyStats(stats, options, group.pane);
    else this.#session.syncDocs();
  }

  /** Closes a document in the backend and removes its tab from
   * every group, activating neighbor tabs where it was active.
   * Splits made while a dirty-close prompt was open mean
   * several groups can show the document at confirm time, so
   * every tab and pane is stripped before any neighbor
   * activates or any group is removed: refreshing a pane that
   * still names the closed document would throw and leave
   * the remaining groups with dead tabs. A neighbor that
   * fails to load clears its pane and the rest still finish;
   * the first failure is rethrown after cleanup. */
  async #closeDocumentLocked(id: number, discard: boolean): Promise<void> {
    this.#session.forgetImage(id);
    await this.#session.backend.close(id, discard);
    this.#session.syncDocs();
    const activations: { group: EditorGroup; neighbor: number }[] = [];
    for (const group of [...this.#groups.groups]) {
      if (!group.tabIds.includes(id)) continue;
      const index = group.tabIds.indexOf(id);
      const wasActive = group.activeId === id;
      const paneShowed = group.pane.stats?.id === id;
      group.tabIds = group.tabIds.filter((tabId) => tabId !== id);
      group.viewStates.delete(id);
      if (paneShowed) this.#groups.clearPane(group.pane);
      if (wasActive) {
        const neighbor =
          group.tabIds[Math.min(Math.max(index, 0), group.tabIds.length - 1)];
        group.activeId = neighbor ?? null;
        if (neighbor !== undefined) {
          activations.push({ group, neighbor });
        } else if (group.id === this.#groups.activeGroupId) {
          this.#session.clearOutline();
        }
      } else if (paneShowed && group.activeId !== null) {
        activations.push({ group, neighbor: group.activeId });
      }
    }
    this.#groups.touchGroups();
    let firstError: unknown = null;
    for (const { group, neighbor } of activations) {
      try {
        if (group.id === this.#groups.activeGroupId) {
          await this.switchToLocked(
            await this.#session.backend.activate(neighbor),
          );
        } else {
          await this.#groups.loadGroupTab(group, neighbor);
        }
      } catch (error) {
        firstError ??= error;
        this.#groups.clearPane(group.pane);
        if (group.activeId === neighbor) group.activeId = null;
        if (group.id === this.#groups.activeGroupId) {
          this.#session.clearOutline();
        }
      }
    }
    for (const group of [...this.#groups.groups]) {
      if (group.tabIds.length === 0 && this.#groups.groups.length > 1) {
        try {
          await this.#groups.removeGroupLocked(group.id);
        } catch (error) {
          firstError ??= error;
        }
      }
    }
    this.#groups.touchGroups();
    if (firstError !== null) throw firstError;
  }

  save(): Promise<void> {
    if (this.#pane.stats && !this.#pane.isImage && this.#pane.stats.path === null) {
      return this.saveAs();
    }
    return this.#session.enqueue(async () => {
      if (!this.#pane.stats || this.#pane.isImage) return;
      const stats = await this.#session.backend.save(this.#pane.stats.id);
      this.#session.setMessage("");
      await this.#session.applyStats(stats);
    });
  }

  /** Saves a document by id without switching tabs. Used by the
   * Settings UI for a settings document open in another tab. */
  saveDocument(id: number): Promise<void> {
    return this.#session.enqueue(async () => {
      const stats = await this.#session.backend.save(id);
      await this.#applyStatsToShowingPane(stats);
    });
  }

  saveAs(): Promise<void> {
    if (!this.#pane.stats || this.#pane.isImage) return Promise.resolve();
    const id = this.#pane.stats.id;
    const groupId = this.#groups.activeGroupId;
    const picked = this.#pickSavePath(id);
    return this.#session.enqueue(async () => {
      await this.#saveAsLocked(id, false, groupId, await picked);
    });
  }

  /** Save-file picker, started outside the queue in the
   * caller's gesture like the open pickers. */
  #pickSavePath(id: number): Promise<string | null> {
    const doc = this.#session.docs.find((entry) => entry.id === id);
    return doc
      ? this.#session.backend.pickSaveFile(doc.name)
      : Promise.resolve(null);
  }

  async #saveAsLocked(
    id: number,
    closeAfter: boolean,
    groupId: number = this.#groups.activeGroupId,
    pickedPath?: string | null,
  ): Promise<void> {
    const doc = this.#session.docs.find((entry) => entry.id === id);
    if (!doc) return;
    const path =
      pickedPath === undefined
        ? await this.#session.backend.pickSaveFile(doc.name)
        : pickedPath;
    if (path === null) {
      if (this.#session.backend.kind === "memory") {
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
    if (!prompt || name === "") return Promise.resolve();
    this.saveAsPrompt = null;
    return this.#session.enqueue(async () => {
      await this.#finishSaveAs(
        prompt.id,
        name,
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
    groupId: number = this.#groups.activeGroupId,
  ): Promise<void> {
    const stats = await this.#session.backend.saveAs(id, path);
    this.#session.setMessage("");
    await this.#applyStatsToShowingPane(stats, { outline: true });
    /* A save-as into the workspace tree appears in Files
     * without reopening the directory: refresh every ancestor
     * listing up to the workspace root and expand the chain,
     * so a file created in a collapsed folder is visible, not
     * merely present on disk. */
    /* The backend may resolve the chosen name against the
     * workspace (the preview does), so trust the saved path. */
    const savedPath = stats.path ?? path;
    const workspace = this.#workspace;
    const workspacePath = workspace.workspacePath;
    if (
      workspacePath !== null &&
      (workspacePath === "" ||
        savedPath.startsWith(`${workspacePath}/`) ||
        savedPath.startsWith(`${workspacePath}\\`))
    ) {
      const separator = savedPath.includes("\\") ? "\\" : "/";
      const ancestors: string[] = [];
      const parentOf = (known: string): string => {
        const at = known.lastIndexOf(separator);
        return at === -1 ? workspacePath : known.slice(0, at);
      };
      let parent = parentOf(savedPath);
      while (parent.length >= workspacePath.length) {
        ancestors.unshift(parent);
        if (parent === workspacePath) break;
        parent = parentOf(parent);
      }
      for (const ancestor of ancestors) {
        await workspace.refreshListing(ancestor).catch(() => undefined);
      }
      workspace.expandDirectories(ancestors);
    }
    if (closeAfter) await this.#closeTabLocked(id, groupId);
  }

  /** Preview save: hand the text to the browser as a download. */
  async #download(id: number): Promise<void> {
    const doc = this.#session.docs.find((entry) => entry.id === id);
    if (!doc) return;
    const lines = await this.#session.backend.getLines(
      id,
      0,
      Number.MAX_SAFE_INTEGER,
    );
    const stats = await this.#session.backend.activate(id);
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
    return this.#session.enqueue(async () => {
      this.#search.invalidateFind();
      const targetId = id ?? this.#pane.stats?.id;
      if (targetId === undefined) return;
      const current = await this.#session.backend.activate(targetId);
      const lastLine = current.lines - 1;
      const tail = await this.#session.backend.getLines(targetId, lastLine, 1);
      const deleted = await this.#session.backend.deleteRange(
        targetId,
        0,
        0,
        lastLine,
        charLength(tail[0] ?? ""),
      );
      const stats = text
        ? await this.#session.backend.insert(targetId, 0, 0, text)
        : deleted;
      await this.#applyStatsToShowingPane(stats, { outline: true });
      if (stats.path) {
        const fullText = isSettingsPath(stats.path) ? text : null;
        this.#session.emitDocumentChanged(stats.path, fullText);
      }
    });
  }
}
