/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { isSettingsPath } from "@palim/settings";
import { charLength } from "@/lib/format";
import type { Pos } from "@/lib/format";
import { hoverPlainText, stripSnippet, wordRangeAt } from "@/lib/lsp";
import type { EditorDocuments } from "@/state/editor-documents.svelte";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { PaneView } from "@/state/pane.svelte";

/* Language-server interactions on the focused pane: diagnostics
 * polling, completion, hover, and go to definition. Rename,
 * references, code actions, and signature help live in the LSP
 * controller (editor.lsp); this controller owns the rest and
 * the locked navigation the LSP controller calls back into. */
interface EditorLanguageDeps {
  session: EditorSession;
  groups: EditorGroups;
  search: EditorSearch;
  documents: () => EditorDocuments;
}

export class EditorLanguage {
  #deps: EditorLanguageDeps;

  #lspTimer: ReturnType<typeof setInterval> | null = null;

  constructor(deps: EditorLanguageDeps) {
    this.#deps = deps;
  }

  get #documents() {
    return this.#deps.documents();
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

  /* Diagnostics publish asynchronously after edits; poll the
   * backend while a supported document is active. The IPC is
   * two small calls, and only on desktop. */
  startLspPoll(): void {
    if (this.#session.backendKind !== "tauri" || this.#lspTimer) return;
    this.#lspTimer = setInterval(() => {
      if (document.hidden) return;
      for (const group of this.#groups.groups) {
        const pane = group.pane;
        if (!pane.stats?.path || pane.isImage) continue;
        if (isSettingsPath(pane.stats.path)) continue;
        const id = pane.stats.id;
        void (async () => {
          try {
            const [status, diagnostics] = await Promise.all([
              this.#session.backend.lspStatus(id),
              this.#session.backend.lspDiagnostics(id),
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
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#pane.filtered) return;
      const { line, column } = this.#pane.cursor;
      try {
        const items = await this.#session.backend.lspCompletion(
          this.#pane.stats.id,
          line,
          column,
        );
        if (items.length === 0) {
          this.#pane.completion = null;
          const status = await this.#session.backend.lspStatus(this.#pane.stats.id);
          if (status.state === "unavailable") {
            this.#session.setMessage(status.message, true);
          }
          return;
        }
        this.#pane.hover = null;
        this.#pane.completion = { items, index: 0, line, column };
      } catch (error) {
        this.#session.setMessage(String(error), true);
      }
    });
  }

  moveCompletion(delta: 1 | -1): void {
    if (!this.#pane.completion) return;
    const count = this.#pane.completion.items.length;
    this.#pane.completion = {
      ...this.#pane.completion,
      index: (this.#pane.completion.index + delta + count) % count,
    };
  }

  closeCompletion(): void {
    this.#pane.completion = null;
  }

  /** Inserts the selected completion, replacing the server's
   * text-edit range or the word at the cursor. */
  acceptCompletion(): Promise<void> {
    const completion = this.#pane.completion;
    this.#pane.completion = null;
    if (!completion) return Promise.resolve();
    const item = completion.items[completion.index];
    if (!item) return Promise.resolve();
    return this.#session.enqueue(async () => {
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      const lineText =
        this.#pane.lines[this.#pane.rowLines.indexOf(completion.line)] ?? "";
      const range = item.range
        ? {
            start: item.range.startColumn,
            end: item.range.endColumn,
          }
        : wordRangeAt(lineText, completion.column);
      if (range.end > range.start) {
        await this.#session.backend.deleteRange(
          this.#pane.stats.id,
          completion.line,
          range.start,
          completion.line,
          range.end,
        );
      }
      const text = stripSnippet(item.insertText);
      const stats = await this.#session.backend.insert(
        this.#pane.stats.id,
        completion.line,
        range.start,
        text,
      );
      this.#pane.cursor = {
        line: completion.line,
        column: range.start + charLength(text),
      };
      this.#pane.anchor = null;
      this.#pane.selecting = false;
      this.#search.invalidateFind();
      await this.#session.applyStats(stats);
    });
  }

  /** Hover at a position (default: the cursor). */
  showHover(pos?: Pos): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      const target = pos ?? this.#pane.cursor;
      try {
        const hover = await this.#session.backend.lspHover(
          this.#pane.stats.id,
          target.line,
          target.column,
        );
        this.#pane.hover = hover
          ? {
              text: hoverPlainText(hover.text),
              line: target.line,
              column: target.column,
            }
          : null;
        if (!hover) {
          const status = await this.#session.backend.lspStatus(this.#pane.stats.id);
          if (status.state === "unavailable") {
            this.#session.setMessage(status.message, true);
          }
        }
      } catch (error) {
        this.#session.setMessage(String(error), true);
      }
    });
  }

  closeHover(): void {
    this.#pane.hover = null;
  }

  /** Go to definition at a position (default: the cursor).
   * Opens the target file in a tab when it is another file. */
  goToDefinition(pos?: Pos): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      const target = pos ?? this.#pane.cursor;
      try {
        const locations = await this.#session.backend.lspDefinition(
          this.#pane.stats.id,
          target.line,
          target.column,
        );
        const location = locations[0];
        if (!location) {
          const status = await this.#session.backend.lspStatus(this.#pane.stats.id);
          this.#session.setMessage(
            status.state === "unavailable"
              ? status.message
              : "No definition found",
            status.state === "unavailable",
          );
          return;
        }
        this.#pane.hover = null;
        this.#pane.completion = null;
        if (location.path !== this.#pane.stats.path) {
          const raw = await this.#session.backend.open(location.path);
          await this.#documents.switchToLocked(raw);
        }
        this.#pane.cursor = { line: location.line, column: location.column };
        this.#pane.anchor = null;
        this.#pane.selecting = false;
        await this.#session.refresh("recenter");
      } catch (error) {
        this.#session.setMessage(String(error), true);
      }
    });
  }

  /** Reloads every pane's document after a workspace edit
   * changed open files under them. Runs locked. */
  async refreshDocumentsLocked(): Promise<void> {
    await this.#session.backend.listDocuments();
    this.#session.syncDocs();
    const refreshed = new Set<number>();
    for (const group of this.#groups.groups) {
      const pane = group.pane;
      if (!pane.stats || pane.isImage || refreshed.has(pane.stats.id)) continue;
      refreshed.add(pane.stats.id);
      const raw = await this.#session.backend.activate(pane.stats.id);
      await this.#session.applyStats(raw, {}, pane);
    }
  }

  /** Opens a location and selects its span. Runs locked. */
  async openLocationLocked(
    path: string,
    line: number,
    column: number,
    endColumn: number,
  ): Promise<void> {
    if (path !== this.#pane.stats?.path) {
      await this.#documents.switchToLocked(await this.#session.backend.open(path));
    }
    this.#pane.anchor = endColumn > column ? { line, column } : null;
    this.#pane.cursor = { line, column: endColumn };
    this.#pane.selecting = false;
    await this.#session.refresh("recenter");
  }
}
