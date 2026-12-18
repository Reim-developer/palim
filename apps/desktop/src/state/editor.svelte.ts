/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { DirectoryEntry, FolderMatch, Stats } from "@palim/editor-core";
import type { Pos, SelectionRange } from "@/lib/format";
import type { SplitOrientation } from "@/lib/groups";
import { EditorChrome } from "@/state/editor-chrome.svelte";
import type { Mode, PanelId } from "@/state/editor-chrome.svelte";
import { EditorDocuments } from "@/state/editor-documents.svelte";
import { EditorEditing } from "@/state/editor-editing.svelte";
import { EditorEncoding } from "@/state/editor-encoding.svelte";
import { EditorGroups } from "@/state/editor-groups.svelte";
import { EditorLanguage } from "@/state/editor-language.svelte";
import { EditorSearch } from "@/state/editor-search.svelte";
import { EditorSession } from "@/state/editor-session.svelte";
import type {
  DocumentListener,
  WorkspaceListener,
} from "@/state/editor-session.svelte";
import { EditorWorkspace } from "@/state/editor-workspace.svelte";
import { LspController } from "@/state/lsp.svelte";
import type { Notification } from "@/state/notifications.svelte";
import type { EditorGroup, PaneView } from "@/state/pane.svelte";

export type {
  EncodingMenuFocus,
  Mode,
  PanelId,
} from "@/state/editor-chrome.svelte";
export type {
  DocumentListener,
  WorkspaceListener,
} from "@/state/editor-session.svelte";

/* Editor state and every operation on it.
 *
 * Components render this state and call these methods; they hold
 * no document logic. The store is a composition root: each
 * responsibility lives in its own controller under state/
 * (session, groups, chrome, documents, workspace, editing,
 * search, language, encoding), which owns its state and logic.
 * This class wires the controllers together and exposes their
 * combined surface unchanged, so components keep one import.
 * Accessors forward to the owning controller's rune state, so
 * reads track exactly as direct fields did; a setter exists
 * only where a component actually writes the field.
 * Rename, references, code actions, and signature help live in
 * the LSP controller: callers use editor.lsp.* directly. */
export class EditorStore {
  #session: EditorSession;
  #groups: EditorGroups;
  #chrome: EditorChrome;
  #documents: EditorDocuments;
  #workspace: EditorWorkspace;
  #editing: EditorEditing;
  #search: EditorSearch;
  #language: EditorLanguage;
  #encoding: EditorEncoding;
  #booted = false;

  readonly backendKind: "tauri" | "memory";
  /** Rename, references, code actions, signature help. */
  readonly lsp: LspController;

  constructor() {
    /* Controllers built later are reached through lazy getters,
     * which break the construction cycles between them (for
     * example groups switch documents, and documents remove
     * groups). No getter runs before construction finishes. */
    let groups!: EditorGroups;
    let chrome!: EditorChrome;
    let search!: EditorSearch;
    let documents!: EditorDocuments;
    let workspace!: EditorWorkspace;
    let language!: EditorLanguage;
    const session = new EditorSession({
      groups: () => groups,
      chrome: () => chrome,
      search: () => search,
    });
    groups = new EditorGroups({
      session,
      documents: () => documents,
      search: () => search,
    });
    chrome = new EditorChrome({ session, groups });
    search = new EditorSearch({
      session,
      groups,
      chrome,
      documents: () => documents,
      workspace: () => workspace,
    });
    this.lsp = new LspController({
      backend: session.backend,
      pane: () => groups.pane,
      enqueue: (operation) => session.enqueue(operation),
      message: (text, sticky) => session.setMessage(text, sticky),
      refreshDocuments: () => language.refreshDocumentsLocked(),
      openLocation: (path, line, column, endColumn) =>
        language.openLocationLocked(path, line, column, endColumn),
      lineText: (line) =>
        groups.pane.lines[groups.pane.rowLines.indexOf(line)] ?? "",
      workspaceRoot: () => workspace.workspacePath || null,
    });
    const editing = new EditorEditing({
      session,
      groups,
      search,
      language: () => language,
      lsp: this.lsp,
    });
    language = new EditorLanguage({
      session,
      groups,
      search,
      documents: () => documents,
    });
    documents = new EditorDocuments({
      session,
      groups,
      search,
      workspace: () => workspace,
    });
    workspace = new EditorWorkspace({
      session,
      groups,
      chrome,
      search,
      documents,
    });
    this.#session = session;
    this.#groups = groups;
    this.#chrome = chrome;
    this.#documents = documents;
    this.#workspace = workspace;
    this.#editing = editing;
    this.#search = search;
    this.#language = language;
    this.#encoding = new EditorEncoding({ session, groups, chrome, search });
    this.backendKind = session.backendKind;
  }

  /* Boot: no document is open until the user opens one (welcome
   * sheet), on either backend. */
  boot(): Promise<void> {
    if (this.#booted) return Promise.resolve();
    this.#booted = true;
    this.#language.startLspPoll();
    return this.#session.enqueue(async () => {
      const workspace = await this.#session.backend.workspace();
      if (workspace) this.#workspace.adoptWorkspace(workspace);
      await this.#session.backend.listDocuments();
      this.#session.syncDocs();
      const first = this.#session.docs[0];
      if (first) {
        const group = this.#groups.activeGroup;
        group.tabIds = this.#session.docs.map((doc) => doc.id);
        group.activeId = first.id;
        this.#groups.touchGroups();
        await this.#session.applyStats(
          await this.#session.backend.activate(first.id),
          { outline: true },
        );
        return;
      }
      await this.#session.refresh();
    });
  }

  /* Groups and layout (editor-groups.svelte.ts). */
  get groups(): EditorGroups["groups"] { return this.#groups.groups; }
  get layout(): EditorGroups["layout"] { return this.#groups.layout; }
  get activeGroupId(): EditorGroups["activeGroupId"] { return this.#groups.activeGroupId; }
  get activeGroup(): EditorGroup { return this.#groups.activeGroup; }
  /** The focused group's pane; document operations act on it. */
  get pane(): PaneView { return this.#groups.pane; }
  get #pane(): PaneView { return this.#groups.pane; }
  groupById(id: number): EditorGroup | undefined { return this.#groups.groupById(id); }
  /** Group ids in visual (layout) order. */
  get groupOrder(): number[] { return this.#groups.groupOrder; }
  focusGroup(groupId: number): Promise<void> {
    return this.#groups.focusGroup(groupId);
  }
  focusNeighborGroup(direction: 1 | -1): Promise<void> {
    return this.#groups.focusNeighborGroup(direction);
  }
  focusGroupAt(index: number): Promise<void> {
    return this.#groups.focusGroupAt(index);
  }
  setSplitRatio(splitId: number, ratio: number): void {
    this.#groups.setSplitRatio(splitId, ratio);
  }
  splitEditor(
    orientation: SplitOrientation,
    docId?: number,
    fromGroupId: number = this.activeGroupId,
  ): Promise<void> {
    return this.#groups.splitEditor(orientation, docId, fromGroupId);
  }
  openPathToSide(path: string): Promise<void> {
    return this.#groups.openPathToSide(path);
  }
  openActiveToSide(): Promise<void> { return this.#groups.openActiveToSide(); }
  moveTab(
    docId: number,
    fromGroupId: number,
    toGroupId: number,
    index?: number,
  ): Promise<void> {
    return this.#groups.moveTab(docId, fromGroupId, toGroupId, index);
  }
  dropTabOnEdge(
    docId: number,
    fromGroupId: number,
    targetGroupId: number,
    edge: "left" | "right" | "top" | "bottom",
  ): Promise<void> {
    return this.#groups.dropTabOnEdge(docId, fromGroupId, targetGroupId, edge);
  }
  openPathInGroup(
    path: string,
    groupId: number,
    edge?: "left" | "right" | "top" | "bottom",
  ): Promise<void> {
    return this.#groups.openPathInGroup(path, groupId, edge);
  }

  /* The focused pane's fields, as before: document operations
   * act on the focused group, so these delegate to its pane. */
  get stats(): PaneView["stats"] { return this.#pane.stats; }
  get topLine(): PaneView["topLine"] { return this.#pane.topLine; }
  get cursor(): PaneView["cursor"] { return this.#pane.cursor; }
  get anchor(): PaneView["anchor"] { return this.#pane.anchor; }
  get selecting(): PaneView["selecting"] { return this.#pane.selecting; }
  get lines(): PaneView["lines"] { return this.#pane.lines; }
  get rowLines(): PaneView["rowLines"] { return this.#pane.rowLines; }
  get filterOpen(): PaneView["filterOpen"] { return this.#pane.filterOpen; }
  get filterQuery(): PaneView["filterQuery"] { return this.#pane.filterQuery; }
  get filterTotal(): PaneView["filterTotal"] { return this.#pane.filterTotal; }
  get followTail(): PaneView["followTail"] { return this.#pane.followTail; }
  get matches(): PaneView["matches"] { return this.#pane.matches; }
  get matchQuery(): PaneView["matchQuery"] { return this.#pane.matchQuery; }
  get findOpen(): PaneView["findOpen"] { return this.#pane.findOpen; }
  get findReplaceOpen(): PaneView["findReplaceOpen"] { return this.#pane.findReplaceOpen; }
  get findQuery(): PaneView["findQuery"] { return this.#pane.findQuery; }
  get findReplacement(): PaneView["findReplacement"] { return this.#pane.findReplacement; }
  get currentMatch(): PaneView["currentMatch"] { return this.#pane.currentMatch; }
  get imageData(): PaneView["imageData"] { return this.#pane.imageData; }
  get imageError(): PaneView["imageError"] { return this.#pane.imageError; }
  get diagnostics(): PaneView["diagnostics"] { return this.#pane.diagnostics; }
  set diagnostics(value: PaneView["diagnostics"]) { this.#pane.diagnostics = value; }
  get lspStatus(): PaneView["lspStatus"] { return this.#pane.lspStatus; }
  get completion(): PaneView["completion"] { return this.#pane.completion; }
  get hover(): PaneView["hover"] { return this.#pane.hover; }
  get rename(): PaneView["rename"] { return this.#pane.rename; }
  get references(): PaneView["references"] { return this.#pane.references; }
  get codeActions(): PaneView["codeActions"] { return this.#pane.codeActions; }
  get signatureHelp(): PaneView["signatureHelp"] { return this.#pane.signatureHelp; }
  get viewportLines(): PaneView["viewportLines"] { return this.#pane.viewportLines; }
  get selection(): SelectionRange | null { return this.#pane.selection; }
  get viewRows(): number { return this.#pane.viewRows; }
  get filtered(): boolean { return this.#pane.filtered; }
  get isImage(): boolean { return this.#pane.isImage; }

  /* Session: documents list, outline, messages, listeners. */
  get docs(): EditorSession["docs"] { return this.#session.docs; }
  get outlineSupported(): EditorSession["outlineSupported"] { return this.#session.outlineSupported; }
  get outline(): EditorSession["outline"] { return this.#session.outline; }
  get message(): EditorSession["message"] { return this.#session.message; }
  /** Visible error notifications, oldest first. */
  get notifications(): Notification[] { return this.#session.notifications; }
  addDocumentListener(listener: DocumentListener): () => void {
    return this.#session.addDocumentListener(listener);
  }
  addWorkspaceListener(listener: WorkspaceListener): () => void {
    return this.#session.addWorkspaceListener(listener);
  }
  dismissNotification(id: number): void { this.#session.dismissNotification(id); }
  notify(message: string): void { this.#session.notify(message); }
  refreshOutline(): Promise<void> { return this.#session.refreshOutline(); }
  setViewportLines(count: number, groupId?: number): void {
    this.#session.setViewportLines(count, groupId);
  }
  acceptExternalStats(raw: Stats): void { this.#session.acceptExternalStats(raw); }

  /* Chrome: panels, palette, mode (editor-chrome.svelte.ts). */
  get panel(): EditorChrome["panel"] { return this.#chrome.panel; }
  get leftOpen(): EditorChrome["leftOpen"] { return this.#chrome.leftOpen; }
  get rightOpen(): EditorChrome["rightOpen"] { return this.#chrome.rightOpen; }
  get focusMode(): EditorChrome["focusMode"] { return this.#chrome.focusMode; }
  get paletteOpen(): EditorChrome["paletteOpen"] { return this.#chrome.paletteOpen; }
  set paletteOpen(value: EditorChrome["paletteOpen"]) { this.#chrome.paletteOpen = value; }
  get menuOpen(): EditorChrome["menuOpen"] { return this.#chrome.menuOpen; }
  set menuOpen(value: EditorChrome["menuOpen"]) { this.#chrome.menuOpen = value; }
  get encodingMenu(): EditorChrome["encodingMenu"] { return this.#chrome.encodingMenu; }
  set encodingMenu(value: EditorChrome["encodingMenu"]) { this.#chrome.encodingMenu = value; }
  get mode(): EditorChrome["mode"] { return this.#chrome.mode; }
  get pendingKeys(): EditorChrome["pendingKeys"] { return this.#chrome.pendingKeys; }
  set pendingKeys(value: EditorChrome["pendingKeys"]) { this.#chrome.pendingKeys = value; }
  showPanel(panel: PanelId): void { this.#chrome.showPanel(panel); }
  togglePanel(panel: PanelId): void { this.#chrome.togglePanel(panel); }
  hideLeftPanel(): void { this.#chrome.hideLeftPanel(); }
  setRightOpen(open: boolean): void { this.#chrome.setRightOpen(open); }
  toggleOutline(): void { this.#chrome.toggleOutline(); }
  toggleFocusMode(): void { this.#chrome.toggleFocusMode(); }
  setMode(mode: Mode): void { this.#chrome.setMode(mode); }

  /* Documents and tabs (editor-documents.svelte.ts). */
  get pendingClose(): EditorDocuments["pendingClose"] { return this.#documents.pendingClose; }
  get saveAsPrompt(): EditorDocuments["saveAsPrompt"] { return this.#documents.saveAsPrompt; }
  closeGroup(groupId: number = this.activeGroupId): Promise<void> {
    return this.#documents.closeGroup(groupId);
  }
  openPath(path: string): Promise<void> { return this.#documents.openPath(path); }
  newDocument(): Promise<void> { return this.#documents.newDocument(); }
  openFile(): Promise<void> { return this.#documents.openFile(); }
  closeOthers(id: number, groupId: number = this.activeGroupId): Promise<void> {
    return this.#documents.closeOthers(id, groupId);
  }
  closeSaved(groupId: number = this.activeGroupId): Promise<void> {
    return this.#documents.closeSaved(groupId);
  }
  activateTab(id: number, groupId?: number): Promise<void> {
    return this.#documents.activateTab(id, groupId);
  }
  closeDocument(
    id: number,
    groupId: number = this.activeGroupId,
  ): Promise<void> {
    return this.#documents.closeDocument(id, groupId);
  }
  closeActiveTab(): Promise<void> { return this.#documents.closeActiveTab(); }
  confirmClose(action: "save" | "discard" | "cancel"): Promise<void> {
    return this.#documents.confirmClose(action);
  }
  save(): Promise<void> { return this.#documents.save(); }
  saveDocument(id: number): Promise<void> { return this.#documents.saveDocument(id); }
  saveAs(): Promise<void> { return this.#documents.saveAs(); }
  confirmSaveAs(name: string): Promise<void> {
    return this.#documents.confirmSaveAs(name);
  }
  cancelSaveAs(): void { this.#documents.cancelSaveAs(); }
  replaceWholeText(text: string, id?: number): Promise<void> {
    return this.#documents.replaceWholeText(text, id);
  }

  /* Workspace and Files tree (editor-workspace.svelte.ts). */
  get workspacePath(): EditorWorkspace["workspacePath"] { return this.#workspace.workspacePath; }
  get workspaceName(): EditorWorkspace["workspaceName"] { return this.#workspace.workspaceName; }
  get directoryEntries(): EditorWorkspace["directoryEntries"] { return this.#workspace.directoryEntries; }
  get truncatedDirectories(): EditorWorkspace["truncatedDirectories"] { return this.#workspace.truncatedDirectories; }
  get expandedDirectories(): EditorWorkspace["expandedDirectories"] { return this.#workspace.expandedDirectories; }
  get selectedPaths(): EditorWorkspace["selectedPaths"] { return this.#workspace.selectedPaths; }
  set selectedPaths(value: EditorWorkspace["selectedPaths"]) { this.#workspace.selectedPaths = value; }
  get fileClipboard(): EditorWorkspace["fileClipboard"] { return this.#workspace.fileClipboard; }
  get pendingDelete(): EditorWorkspace["pendingDelete"] { return this.#workspace.pendingDelete; }
  openDirectory(): Promise<void> { return this.#workspace.openDirectory(); }
  toggleDirectory(path: string): Promise<void> {
    return this.#workspace.toggleDirectory(path);
  }
  refreshTree(): Promise<void> { return this.#workspace.refreshTree(); }
  openEntry(entry: DirectoryEntry): Promise<void> {
    return this.#workspace.openEntry(entry);
  }
  collapseAll(): void { this.#workspace.collapseAll(); }
  createEntry(
    parent: string,
    name: string,
    isDirectory: boolean,
  ): Promise<void> {
    return this.#workspace.createEntry(parent, name, isDirectory);
  }
  renameEntry(path: string, newName: string): Promise<void> {
    return this.#workspace.renameEntry(path, newName);
  }
  transferEntries(
    paths: string[],
    destinationDirectory: string,
    copy: boolean,
  ): Promise<void> {
    return this.#workspace.transferEntries(paths, destinationDirectory, copy);
  }
  setFileClipboard(paths: string[], cut: boolean): void {
    this.#workspace.setFileClipboard(paths, cut);
  }
  pasteInto(destinationDirectory: string): Promise<void> {
    return this.#workspace.pasteInto(destinationDirectory);
  }
  requestDelete(paths: string[]): Promise<void> {
    return this.#workspace.requestDelete(paths);
  }
  confirmDelete(): Promise<void> { return this.#workspace.confirmDelete(); }
  cancelDelete(): void { this.#workspace.cancelDelete(); }
  revealEntry(path: string): Promise<void> { return this.#workspace.revealEntry(path); }
  copyPath(path: string, relative: boolean): Promise<void> {
    return this.#workspace.copyPath(path, relative);
  }
  openDroppedPaths(paths: string[], groupId?: number): Promise<void> {
    return this.#workspace.openDroppedPaths(paths, groupId);
  }
  copyDroppedPaths(
    paths: string[],
    destinationDirectory: string,
  ): Promise<void> {
    return this.#workspace.copyDroppedPaths(paths, destinationDirectory);
  }
  importDroppedFiles(
    directory: string | null,
    dropped: { files: { path: string; file: File }[]; directories: string[] },
    groupId?: number,
  ): Promise<void> {
    return this.#workspace.importDroppedFiles(directory, dropped, groupId);
  }

  /* Editing and cursor motion (editor-editing.svelte.ts). */
  undo(): Promise<void> { return this.#editing.undo(); }
  redo(): Promise<void> { return this.#editing.redo(); }
  insertText(text: string): Promise<void> { return this.#editing.insertText(text); }
  backspace(): Promise<void> { return this.#editing.backspace(); }
  deleteChar(): Promise<void> { return this.#editing.deleteChar(); }
  moveCursor(line: number, column: number, extend: boolean): Promise<void> {
    return this.#editing.moveCursor(line, column, extend);
  }
  goTo(line: number, column: number): Promise<void> {
    return this.#editing.goTo(line, column);
  }
  wordMove(direction: 1 | -1): Promise<void> {
    return this.#editing.wordMove(direction);
  }
  toggleSelect(): void { this.#editing.toggleSelect(); }
  clearSelection(): void { this.#editing.clearSelection(); }
  selectAll(): Promise<void> { return this.#editing.selectAll(); }
  copySelection(): Promise<void> { return this.#editing.copySelection(); }
  cutSelection(): Promise<void> { return this.#editing.cutSelection(); }
  paste(): Promise<void> { return this.#editing.paste(); }
  mouseDown(pos: Pos, extend: boolean): Promise<void> {
    return this.#editing.mouseDown(pos, extend);
  }
  mouseDrag(pos: Pos): Promise<void> { return this.#editing.mouseDrag(pos); }
  mouseUp(): void { this.#editing.mouseUp(); }
  scrollBy(deltaLines: number, groupId?: number): Promise<void> {
    return this.#editing.scrollBy(deltaLines, groupId);
  }
  scrollTo(topLine: number, groupId?: number): Promise<void> {
    return this.#editing.scrollTo(topLine, groupId);
  }

  /* Find, filter, tail, folder search (editor-search.svelte.ts). */
  get searchQuery(): EditorSearch["searchQuery"] { return this.#search.searchQuery; }
  set searchQuery(value: EditorSearch["searchQuery"]) { this.#search.searchQuery = value; }
  get searchCaseSensitive(): EditorSearch["searchCaseSensitive"] { return this.#search.searchCaseSensitive; }
  get searchWholeWord(): EditorSearch["searchWholeWord"] { return this.#search.searchWholeWord; }
  get searchScope(): EditorSearch["searchScope"] { return this.#search.searchScope; }
  get searchResult(): EditorSearch["searchResult"] { return this.#search.searchResult; }
  get searchBusy(): EditorSearch["searchBusy"] { return this.#search.searchBusy; }
  get searchScopeOptions(): EditorSearch["searchScopeOptions"] { return this.#search.searchScopeOptions; }
  openFilter(): Promise<void> { return this.#search.openFilter(); }
  applyFilter(query: string): Promise<void> { return this.#search.applyFilter(query); }
  closeFilter(): Promise<void> { return this.#search.closeFilter(); }
  toggleFollowTail(): void { this.#search.toggleFollowTail(); }
  openSearch(scope?: string | null): Promise<void> {
    return this.#search.openSearch(scope);
  }
  scheduleFolderSearch(): void { this.#search.scheduleFolderSearch(); }
  runFolderSearch(): Promise<void> { return this.#search.runFolderSearch(); }
  toggleSearchCase(): void { this.#search.toggleSearchCase(); }
  toggleSearchWholeWord(): void { this.#search.toggleSearchWholeWord(); }
  setSearchScope(scope: string | null): void { this.#search.setSearchScope(scope); }
  refreshSearchScopes(): Promise<void> { return this.#search.refreshSearchScopes(); }
  openSearchMatch(match: FolderMatch): Promise<void> {
    return this.#search.openSearchMatch(match);
  }
  openFind(options: { replace?: boolean; query?: string } = {}): Promise<void> {
    return this.#search.openFind(options);
  }
  closeFind(): void { this.#search.closeFind(); }
  runFind(query: string, jump = false): Promise<void> {
    return this.#search.runFind(query, jump);
  }
  findStep(direction: 1 | -1): Promise<void> {
    return this.#search.findStep(direction);
  }
  replaceAll(query: string, replacement: string): Promise<void> {
    return this.#search.replaceAll(query, replacement);
  }

  /* Language server (editor-language.svelte.ts, plus editor.lsp). */
  triggerCompletion(): Promise<void> { return this.#language.triggerCompletion(); }
  moveCompletion(delta: 1 | -1): void { this.#language.moveCompletion(delta); }
  closeCompletion(): void { this.#language.closeCompletion(); }
  acceptCompletion(): Promise<void> { return this.#language.acceptCompletion(); }
  showHover(pos?: Pos): Promise<void> { return this.#language.showHover(pos); }
  closeHover(): void { this.#language.closeHover(); }
  goToDefinition(pos?: Pos): Promise<void> {
    return this.#language.goToDefinition(pos);
  }

  /* Encoding and line endings (editor-encoding.svelte.ts). */
  get pendingEncodingReopen(): EditorEncoding["pendingEncodingReopen"] { return this.#encoding.pendingEncodingReopen; }
  applyEncoding(encoding: string, mode: "convert" | "reopen"): Promise<void> {
    return this.#encoding.applyEncoding(encoding, mode);
  }
  confirmEncodingReopen(): Promise<void> {
    return this.#encoding.confirmEncodingReopen();
  }
  cancelEncodingReopen(): void { this.#encoding.cancelEncodingReopen(); }
  applyLineEnding(lineEnding: string): Promise<void> {
    return this.#encoding.applyLineEnding(lineEnding);
  }
}

export const editor = new EditorStore();
