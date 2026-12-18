/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { Stats } from "@palim/editor-core";
import {
  groupLeaf,
  layoutGroupIds,
  neighborGroupId,
  removeFromLayout,
  setLayoutRatio,
  splitLayout,
} from "@/lib/groups";
import type { LayoutNode, SplitOrientation } from "@/lib/groups";
import type { EditorDocuments } from "@/state/editor-documents.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import { createGroup, PaneView } from "@/state/pane.svelte";
import type { EditorGroup } from "@/state/pane.svelte";

/* Editor groups (split editor): the layout is a binary tree of
 * groups, each group owns its tab order and a PaneView. Document
 * operations act on the focused group's pane; inactive panes keep
 * rendering their own view and are refreshed when their document
 * changes. A document open in several groups is one backend
 * document with several views; it closes only when its last tab
 * closes. */
interface EditorGroupsDeps {
  session: EditorSession;
  documents: () => EditorDocuments;
  search: () => EditorSearch;
}

export class EditorGroups {
  #deps: EditorGroupsDeps;

  /** Editor groups in creation order; the layout tree decides
   * where each one renders. Reassigned on group changes so tab
   * rows re-render; pane fields are rune state of their own. */
  groups = $state.raw<EditorGroup[]>([createGroup(1)]);
  layout = $state<LayoutNode>(groupLeaf(1));
  activeGroupId = $state(1);
  #nextGroupId = 2;
  #nextSplitId = 1;

  constructor(deps: EditorGroupsDeps) {
    this.#deps = deps;
  }

  get #documents() {
    return this.#deps.documents();
  }

  get #search() {
    return this.#deps.search();
  }

  get #session() {
    return this.#deps.session;
  }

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

  /** Reassigns the groups array so tab rows re-render after a
   * group mutation (tab order, active tab, membership). */
  touchGroups(): void {
    this.groups = [...this.groups];
  }

  /** Groups showing a document, in visual order. */
  groupsShowing(id: number): EditorGroup[] {
    return this.groupOrder
      .map((groupId) => this.groupById(groupId))
      .filter(
        (group): group is EditorGroup =>
          group !== undefined && group.tabIds.includes(id),
      );
  }

  saveViewState(group: EditorGroup = this.activeGroup): void {
    const pane = group.pane;
    if (!pane.stats) return;
    group.viewStates.set(pane.stats.id, {
      cursor: { ...pane.cursor },
      topLine: pane.topLine,
    });
  }

  /** Adds a tab to a group (once) and makes it the group's
   * active tab. */
  adoptTab(group: EditorGroup, id: number): void {
    if (!group.tabIds.includes(id)) group.tabIds = [...group.tabIds, id];
    group.activeId = id;
    this.touchGroups();
  }

  /** Focuses a group: outline, status bar, and commands follow
   * it. A filtered pane re-applies its filter, because the
   * backend filter index holds one query per document. */
  focusGroup(groupId: number): Promise<void> {
    return this.#session.enqueue(async () => {
      await this.focusGroupLocked(groupId);
    });
  }

  async focusGroupLocked(groupId: number): Promise<void> {
    const group = this.groupById(groupId);
    if (!group || groupId === this.activeGroupId) return;
    this.pane.completion = null;
    this.pane.hover = null;
    this.activeGroupId = groupId;
    const pane = group.pane;
    if (
      pane.stats &&
      !this.#session.docs.some((doc) => doc.id === pane.stats?.id)
    ) {
      /* The pane names a closed document; clear it rather
       * than refreshing it and failing the focus change. */
      this.clearPane(pane);
    }
    if (pane.stats) {
      if (pane.filtered && pane.filterQuery) {
        const { total } = await this.#session.backend
          .setFilter(pane.stats.id, pane.filterQuery)
          .catch(() => ({ total: pane.filterTotal ?? 0 }));
        pane.filterTotal = total;
      }
      await this.#session.refresh("scroll", pane);
      await this.#session.refreshOutlineLocked(pane.stats);
    } else {
      this.#session.clearOutline();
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
    return this.#session.enqueue(async () => {
      /* Validate before mutating: a chosen tab must belong to
       * the source group and still be open, or no split is
       * created at all. */
      const source = this.groupById(fromGroupId);
      if (!source) return;
      const targetId = docId ?? source.activeId;
      if (
        targetId !== null &&
        (!source.tabIds.includes(targetId) ||
          !this.#session.docs.some((doc) => doc.id === targetId))
      ) {
        return;
      }
      const group = this.#createSplit(source.id, orientation);
      if (targetId !== null && targetId !== undefined) {
        this.adoptTab(group, targetId);
        if (source.pane.stats?.id === targetId) {
          this.#copyPane(source.pane, group.pane);
        } else {
          const saved = source.viewStates.get(targetId);
          if (saved) {
            group.pane.cursor = { ...saved.cursor };
            group.pane.topLine = saved.topLine;
          }
          const raw = await this.#session.backend.activate(targetId);
          await this.#session.applyStats(raw, {}, group.pane);
        }
      }
      this.activeGroupId = group.id;
      if (group.pane.stats) {
        await this.#session.refresh("scroll", group.pane);
        await this.#session.refreshOutlineLocked(group.pane.stats);
      }
    });
  }

  /** Open to the side: the document opens in the next group,
   * splitting right first when there is only one group. The
   * source group keeps its tab; the side group gets its own. */
  openPathToSide(path: string): Promise<void> {
    return this.#session.enqueue(async () => {
      const raw = await this.#session.backend.open(path);
      await this.#openToSideLocked(raw);
    });
  }

  /** The active document, opened to the side. */
  openActiveToSide(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (!this.pane.stats) return;
      const raw = await this.#session.backend.activate(this.pane.stats.id);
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
      await this.#session.refresh("scroll", target.pane);
      await this.#session.refreshOutlineLocked(target.pane.stats);
      return;
    }
    this.adoptTab(target, raw.id);
    this.#session.resetDocumentView(target.pane);
    if (sourcePane.stats?.id === raw.id) {
      const cursor = { ...sourcePane.cursor };
      const topLine = sourcePane.topLine;
      await this.#session.applyStats(raw, { outline: true }, target.pane);
      target.pane.cursor = cursor;
      target.pane.topLine = topLine;
      await this.#session.refresh("scroll", target.pane);
    } else {
      await this.#session.applyStats(raw, { outline: true }, target.pane);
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
    return this.#session.enqueue(async () => {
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
      this.touchGroups();
      await this.focusGroupLocked(to.id);
      if (to.activeId !== docId) {
        const raw = await this.#session.backend.activate(docId);
        await this.#documents.switchToLocked(raw);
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
      this.#session.resetDocumentView(to.pane);
      if (saved) {
        to.pane.cursor = { ...saved.cursor };
        to.pane.topLine = saved.topLine;
      }
      await this.#session.applyStats(
        await this.#session.backend.activate(docId),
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
        await this.loadGroupTab(from, neighbor);
      } else {
        from.activeId = null;
        this.clearPane(from.pane);
      }
    }
    this.touchGroups();
    this.activeGroupId = to.id;
    if (to.pane.stats) {
      await this.#session.refresh("scroll", to.pane);
      await this.#session.refreshOutlineLocked(to.pane.stats);
    }
    if (from.tabIds.length === 0 && this.groups.length > 1) {
      await this.removeGroupLocked(from.id);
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
    return this.#session.enqueue(async () => {
      const from = this.groupById(fromGroupId);
      const target = this.groupById(targetGroupId);
      /* Validate before splitting: the tab must belong to the
       * source group and still be open. */
      if (!from || !target || !from.tabIds.includes(docId)) return;
      if (!this.#session.docs.some((doc) => doc.id === docId)) return;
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
    return this.#session.enqueue(async () => {
      let target = this.groupById(groupId) ?? this.activeGroup;
      /* Open before splitting, so a failed open leaves the
       * layout untouched. */
      const raw = await this.#session.backend.open(path);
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
      await this.#documents.switchToLocked(raw);
    });
  }

  /** Loads a group's active tab into its pane without focusing
   * the group (neighbor activation after a tab leaves). */
  async loadGroupTab(group: EditorGroup, id: number): Promise<void> {
    this.#session.resetDocumentView(group.pane);
    const saved = group.viewStates.get(id);
    if (saved) {
      group.pane.cursor = { ...saved.cursor };
      group.pane.topLine = saved.topLine;
    }
    const raw = await this.#session.backend.activate(id);
    await this.#session.applyStats(raw, {}, group.pane);
  }

  clearPane(pane: PaneView): void {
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
    this.#search.stopFollowTail(pane);
  }

  /** Removes a group from the layout and focuses a neighbor.
   * The last group stays, empty. Callers close or move its
   * tabs first. */
  async removeGroupLocked(groupId: number): Promise<void> {
    if (this.groups.length < 2) return;
    const neighbor = neighborGroupId(this.layout, groupId, 1);
    const layout = removeFromLayout(this.layout, groupId);
    if (layout) this.layout = layout;
    const group = this.groupById(groupId);
    if (group) this.#search.stopFollowTail(group.pane);
    this.groups = this.groups.filter((entry) => entry.id !== groupId);
    if (this.activeGroupId === groupId) {
      this.activeGroupId = neighbor;
      const pane = this.pane;
      if (
        pane.stats &&
        this.#session.docs.some((doc) => doc.id === pane.stats?.id)
      ) {
        await this.#session.refresh("scroll", pane);
        await this.#session.refreshOutlineLocked(pane.stats);
      } else {
        /* The neighbor pane names a document that is no
         * longer open; clear it instead of refreshing a
         * closed document and aborting the removal. */
        if (pane.stats) this.clearPane(pane);
        this.#session.clearOutline();
      }
    }
  }
}
