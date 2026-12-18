/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { Backend, LspCodeAction } from "@palim/editor-core";
import {
  applySummaryText,
  hoverPlainText,
  mergeApplySummaries,
  wordRangeAt,
} from "@/lib/lsp";
import type { PaneView } from "@/state/pane.svelte";
/* Rename, references, code actions, and signature help.
 * The editor store owns documents, the operation queue, and
 * navigation; this controller owns the four popups and
 * talks to the store through the host interface. Workspace
 * edits are opaque here: the backend converts and applies
 * them against current text. Open files stay dirty after
 * an apply; files that were not open are saved, and the
 * summary message says so. */
export interface LspHost {
  backend: Backend;
  pane(): PaneView;
  /** Serializes with edits, like every document operation. */
  enqueue(operation: () => Promise<void>): Promise<void>;
  message(text: string, sticky?: boolean): void;
  /** Reloads stats and line windows after an edit landed. */
  refreshDocuments(): Promise<void>;
  /** Opens a location and selects its span. Runs locked. */
  openLocation(path: string, line: number, column: number, endColumn: number): Promise<void>;
  lineText(line: number): string;
  /** Workspace folder containing applied edits, or null
   * when no folder is open (then only open documents may
   * be edited). */
  workspaceRoot(): string | null;
}
export class LspController {
  #host: LspHost;
  #signatureTimer: ReturnType<typeof setTimeout> | null = null;
  constructor(host: LspHost) {
    this.#host = host;
  }
  get #pane(): PaneView {
    return this.#host.pane();
  }
  /** Closes every language-server popup on the pane. */
  closePopups(): void {
    const pane = this.#pane;
    pane.rename = null;
    pane.references = null;
    pane.codeActions = null;
    pane.signatureHelp = null;
    pane.hover = null;
    pane.completion = null;
  }
  /** The document id to act on, or null with the reason
   * already reported. */
  async #documentId(): Promise<number | null> {
    const pane = this.#pane;
    if (!pane.stats || pane.isImage) return null;
    if (pane.filtered) {
      this.#host.message("Clear the filter first");
      return null;
    }
    const status = await this.#host.backend.lspStatus(pane.stats.id);
    if (status.state === "unavailable") {
      this.#host.message(status.message, true);
      return null;
    }
    if (status.state === "unsupported") {
      this.#host.message("No language server for this file type");
      return null;
    }
    return pane.stats.id;
  }
  /** Opens the rename prompt for the symbol at the cursor,
   * prefilled with its current name. */
  renameSymbol(): Promise<void> {
    return this.#host.enqueue(async () => {
      const id = await this.#documentId();
      if (id === null) return;
      const pane = this.#pane;
      const { line, column } = pane.cursor;
      let placeholder: string | null = null;
      try {
        const prepared = await this.#host.backend.lspPrepareRename(id, line, column);
        placeholder = prepared?.placeholder ?? null;
      } catch {
        /* A server without prepare support still renames;
         * the rename request itself reports refusal. */
      }
      if (!placeholder) {
        const text = this.#host.lineText(line);
        const range = wordRangeAt(text, column);
        placeholder = Array.from(text).slice(range.start, range.end).join("");
      }
      this.closePopups();
      pane.rename = { name: placeholder, line, column };
    });
  }
  closeRename(): void {
    this.#pane.rename = null;
  }
  /** Applies the rename prompt's new name everywhere. */
  confirmRename(): Promise<void> {
    const pane = this.#pane;
    const rename = pane.rename;
    if (!rename) return Promise.resolve();
    const newName = rename.name;
    if (!newName || /\s/.test(newName)) {
      this.#host.message("New name must be one identifier without spaces", true);
      return Promise.resolve();
    }
    pane.rename = null;
    return this.#host.enqueue(async () => {
      const id = await this.#documentId();
      if (id === null || !pane.stats) return;
      try {
        const edit = await this.#host.backend.lspRename(id, rename.line, rename.column, newName);
        const summary = await this.#host.backend.lspApplyEdit(
          edit,
          this.#host.workspaceRoot(),
        );
        await this.#host.refreshDocuments();
        this.#host.message(applySummaryText("Renamed", summary));
      } catch (error) {
        this.#host.message(String(error), true);
      }
    });
  }
  /** Lists references to the symbol at the cursor. */
  findReferences(): Promise<void> {
    return this.#host.enqueue(async () => {
      const id = await this.#documentId();
      if (id === null) return;
      const pane = this.#pane;
      try {
        const { line, column } = pane.cursor;
        const items = await this.#host.backend.lspReferences(id, line, column);
        if (items.length === 0) {
          this.#host.message("No references found");
          return;
        }
        this.closePopups();
        pane.references = { items, index: 0 };
      } catch (error) {
        this.#host.message(String(error), true);
      }
    });
  }
  moveReferences(delta: 1 | -1): void {
    const references = this.#pane.references;
    if (!references) return;
    const count = references.items.length;
    this.#pane.references = {
      ...references,
      index: (references.index + delta + count) % count,
    };
  }
  closeReferences(): void {
    this.#pane.references = null;
  }
  /** Opens the selected reference, or the one at `index`. */
  openReference(index?: number): Promise<void> {
    const pane = this.#pane;
    const references = pane.references;
    if (!references) return Promise.resolve();
    const location = references.items[index ?? references.index];
    pane.references = null;
    if (!location) return Promise.resolve();
    return this.#host.enqueue(async () => {
      const endColumn = location.endLine === location.line ? location.endColumn : location.column;
      await this.#host.openLocation(location.path, location.line, location.column, endColumn);
    });
  }
  /** Lists code actions for the selection or cursor. */
  showCodeActions(): Promise<void> {
    return this.#host.enqueue(async () => {
      const id = await this.#documentId();
      if (id === null) return;
      const pane = this.#pane;
      const selection = pane.selection;
      const start = selection?.start ?? pane.cursor;
      const end = selection?.end ?? pane.cursor;
      try {
        const backend = this.#host.backend;
        const items = await backend.lspCodeActions(id, start.line, start.column, end.line, end.column);
        if (items.length === 0) {
          this.#host.message("No code actions available");
          return;
        }
        this.closePopups();
        pane.codeActions = { items, index: 0 };
      } catch (error) {
        this.#host.message(String(error), true);
      }
    });
  }
  moveCodeActions(delta: 1 | -1): void {
    const codeActions = this.#pane.codeActions;
    if (!codeActions) return;
    const count = codeActions.items.length;
    this.#pane.codeActions = {
      ...codeActions,
      index: (codeActions.index + delta + count) % count,
    };
  }
  closeCodeActions(): void {
    this.#pane.codeActions = null;
  }
  /** Runs the selected code action, or the one at `index`.
   * An action with both an edit and a command runs both,
   * edit first, as the protocol specifies; an action whose
   * edit still needs resolving resolves first, then runs
   * whatever halves the resolved action carries. */
  applyCodeAction(index?: number): Promise<void> {
    const pane = this.#pane;
    const codeActions = pane.codeActions;
    if (!codeActions) return Promise.resolve();
    const action = codeActions.items[index ?? codeActions.index];
    if (!action) return Promise.resolve();
    if (action.disabledReason) {
      this.#host.message(action.disabledReason, true);
      return Promise.resolve();
    }
    pane.codeActions = null;
    return this.#host.enqueue(async () => {
      const id = await this.#documentId();
      if (id === null) return;
      try {
        const summary = await this.#runCodeAction(id, action);
        await this.#host.refreshDocuments();
        this.#host.message(applySummaryText(action.title, summary));
      } catch (error) {
        this.#host.message(String(error), true);
      }
    });
  }
  async #runCodeAction(id: number, action: LspCodeAction) {
    const backend = this.#host.backend;
    const root = this.#host.workspaceRoot();
    let { edit, command } = action;
    if (!edit && action.data !== null && action.data !== undefined) {
      const resolved = await backend.lspResolveCodeAction(id, action);
      if (resolved.disabledReason) throw new Error(resolved.disabledReason);
      edit = resolved.edit ?? edit;
      command = resolved.command ?? command;
    }
    if (!edit && !command) {
      throw new Error("Code action gave no edit or command");
    }
    let summary = { files: 0, edits: 0, savedFiles: 0 };
    if (edit) {
      summary = mergeApplySummaries(
        summary,
        await backend.lspApplyEdit(edit, root),
      );
    }
    if (command) {
      summary = mergeApplySummaries(
        summary,
        await backend.lspExecuteCommand(id, command, root),
      );
    }
    return summary;
  }
  /** Signature help at the cursor. With `quiet`, an empty
   * answer closes the popup instead of reporting, which is
   * what typing triggers want. */
  showSignatureHelp(quiet = false): Promise<void> {
    return this.#host.enqueue(async () => {
      const pane = this.#pane;
      if (!pane.stats || pane.isImage || pane.filtered) return;
      const { line, column } = pane.cursor;
      try {
        const help = await this.#host.backend.lspSignatureHelp(pane.stats.id, line, column);
        if (!help) {
          pane.signatureHelp = null;
          if (!quiet) {
            const id = await this.#documentId();
            if (id !== null) this.#host.message("No signature help here");
          }
          return;
        }
        pane.hover = null;
        pane.signatureHelp = { help, line, column };
      } catch (error) {
        pane.signatureHelp = null;
        if (!quiet) this.#host.message(String(error), true);
      }
    });
  }
  /** Refreshes an open signature popup after typing,
   * debounced so a burst of keys is one request. */
  scheduleSignatureRefresh(): void {
    if (!this.#pane.signatureHelp) return;
    if (this.#signatureTimer) clearTimeout(this.#signatureTimer);
    this.#signatureTimer = setTimeout(() => {
      this.#signatureTimer = null;
      void this.showSignatureHelp(true);
    }, 150);
  }
  closeSignatureHelp(): void {
    this.#pane.signatureHelp = null;
  }
}
/** Documentation flattened for the signature popup. */
export function signatureDocumentation(text: string | null): string {
  return text ? hoverPlainText(text) : "";
}
