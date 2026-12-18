/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { charLength, clamp, MAX_WINDOW_LINES } from "@/lib/format";
import type { Pos } from "@/lib/format";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorLanguage } from "@/state/editor-language.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { LspController } from "@/state/lsp.svelte";
import type { PaneView } from "@/state/pane.svelte";

/* Editing and cursor motion on the focused pane: insert, delete,
 * undo, word motion, selection, clipboard, mouse, and scrolling.
 * Every operation serializes through the session queue. */
interface EditorEditingDeps {
  session: EditorSession;
  groups: EditorGroups;
  search: EditorSearch;
  language: () => EditorLanguage;
  lsp: LspController;
}

export class EditorEditing {
  #deps: EditorEditingDeps;

  constructor(deps: EditorEditingDeps) {
    this.#deps = deps;
  }

  get #groups() {
    return this.#deps.groups;
  }

  get #language() {
    return this.#deps.language();
  }

  get #lsp() {
    return this.#deps.lsp;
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

  undo(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      this.#search.stopFollowTail();
      this.#search.invalidateFind();
      this.#pane.anchor = null;
      this.#pane.selecting = false;
      const stats = await this.#session.backend.undo(this.#pane.stats.id);
      await this.#session.applyStats(stats);
    });
  }

  redo(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      this.#search.stopFollowTail();
      this.#search.invalidateFind();
      this.#pane.anchor = null;
      this.#pane.selecting = false;
      const stats = await this.#session.backend.redo(this.#pane.stats.id);
      await this.#session.applyStats(stats);
    });
  }

  async #deleteSelection(): Promise<boolean> {
    const sel = this.#pane.selection;
    if (!sel || !this.#pane.stats) return false;
    const stats = await this.#session.backend.deleteRange(this.#pane.stats.id,
      sel.start.line,
      sel.start.column,
      sel.end.line,
      sel.end.column,
    );
    this.#pane.cursor = { ...sel.start };
    this.#pane.anchor = null;
    this.#pane.selecting = false;
    await this.#session.applyStats(stats);
    return true;
  }

  insertText(text: string): Promise<void> {
    this.#pane.completion = null;
    this.#pane.hover = null;
    this.#pane.references = null;
    this.#pane.codeActions = null;
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      this.#search.stopFollowTail();
      this.#search.invalidateFind();
      const sel = this.#pane.selection;
      if (sel) {
        await this.#session.backend.deleteRange(this.#pane.stats.id,
          sel.start.line,
          sel.start.column,
          sel.end.line,
          sel.end.column,
        );
        this.#pane.cursor = { ...sel.start };
        this.#pane.anchor = null;
        this.#pane.selecting = false;
      }
      const { line, column } = this.#pane.cursor;
      const stats = await this.#session.backend.insert(
        this.#pane.stats.id,
        line,
        column,
        text,
      );
      const parts = text.split("\n");
      const last = parts[parts.length - 1] ?? "";
      this.#pane.cursor =
        parts.length > 1
          ? { line: line + parts.length - 1, column: charLength(last) }
          : { line, column: column + charLength(text) };
      await this.#session.applyStats(stats);
      if (text === ".") void this.#language.triggerCompletion();
    });
  }

  backspace(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      this.#search.stopFollowTail();
      this.#search.invalidateFind();
      if (await this.#deleteSelection()) return;
      const { line, column } = this.#pane.cursor;
      if (column > 0) {
        const stats = await this.#session.backend.deleteRange(this.#pane.stats.id,
          line,
          column - 1,
          line,
          column,
        );
        this.#pane.cursor = { line, column: column - 1 };
        await this.#session.applyStats(stats);
      } else if (line > 0) {
        const previous = await this.#session.backend.getLines(
          this.#pane.stats.id,
          line - 1,
          1,
        );
        const previousLength = charLength(previous[0] ?? "");
        const stats = await this.#session.backend.deleteRange(this.#pane.stats.id,
          line - 1,
          previousLength,
          line,
          0,
        );
        this.#pane.cursor = { line: line - 1, column: previousLength };
        await this.#session.applyStats(stats);
      }
    });
  }

  deleteChar(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats || this.#search.blockedByFilter()) return;
      this.#search.stopFollowTail();
      this.#search.invalidateFind();
      if (await this.#deleteSelection()) return;
      const { line, column } = this.#pane.cursor;
      const current = this.#pane.lines[this.#pane.rowLines.indexOf(line)] ?? "";
      if (column < charLength(current)) {
        const stats = await this.#session.backend.deleteRange(this.#pane.stats.id,
          line,
          column,
          line,
          column + 1,
        );
        await this.#session.applyStats(stats);
      } else if (line + 1 < this.#pane.stats.lines) {
        const stats = await this.#session.backend.deleteRange(
          this.#pane.stats.id,
          line,
          column,
          line + 1,
          0,
        );
        await this.#session.applyStats(stats);
      }
    });
  }

  moveCursor(line: number, column: number, extend: boolean): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      this.#pane.anchor = extend
        ? (this.#pane.anchor ?? { ...this.#pane.cursor })
        : null;
      let target = clamp(line, 0, this.#pane.stats.lines - 1);
      if (this.#pane.filtered && target !== this.#pane.cursor.line) {
        /* Vertical motion steps through filtered rows. A jump
         * past one row means top/bottom of the view. */
        const row = await this.#session.backend.rowOfLine(
          this.#pane.stats.id,
          this.#pane.cursor.line,
        );
        if (row !== null) {
          const delta = target - this.#pane.cursor.line;
          const targetRow =
            Math.abs(delta) > 1
              ? delta > 0
                ? this.#pane.viewRows - 1
                : 0
              : clamp(row + delta, 0, Math.max(0, this.#pane.viewRows - 1));
          const rows = await this.#session.backend.getFilteredLines(
            this.#pane.stats.id,
            targetRow,
            1,
          );
          if (rows[0]) target = rows[0].line;
        }
      }
      this.#pane.cursor = { line: target, column: Math.max(0, column) };
      await this.#session.refresh();
    });
  }

  goTo(line: number, column: number): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (this.#pane.stats && this.#pane.filtered) {
        const row = await this.#session.backend.rowOfLine(this.#pane.stats.id, line);
        if (row === null) await this.#search.clearFilterLocked();
      }
      this.#pane.cursor = { line, column };
      this.#pane.anchor = null;
      this.#pane.selecting = false;
      await this.#session.refresh("recenter");
    });
  }

  wordMove(direction: 1 | -1): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      /* Fetch a window around the cursor, never the whole
       * document: word motion in a huge log stays O(window).
       * The window doubles while the target sits on its edge. */
      let span = MAX_WINDOW_LINES / 2;
      for (;;) {
        const start = Math.max(0, this.#pane.cursor.line - span);
        const lines = await this.#session.backend.getLines(
          this.#pane.stats.id,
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
            entry.line === this.#pane.cursor.line &&
            entry.column === this.#pane.cursor.column,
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
            start + lines.length < this.#pane.stats.lines) ||
          (direction < 0 && target.line <= start && start > 0);
        if (atEdge && span < 102400) {
          span *= 4;
          continue;
        }
        this.#pane.anchor = this.#pane.selecting
          ? (this.#pane.anchor ?? { ...this.#pane.cursor })
          : null;
        this.#pane.cursor = { line: target.line, column: target.column };
        await this.#session.refresh();
        return;
      }
    });
  }

  toggleSelect(): void {
    if (this.#pane.selecting) {
      this.#pane.selecting = false;
      this.#pane.anchor = null;
    } else {
      this.#pane.selecting = true;
      this.#pane.anchor = { ...this.#pane.cursor };
    }
  }

  clearSelection(): void {
    this.#pane.selecting = false;
    this.#pane.anchor = null;
  }

  selectAll(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (!this.#pane.stats) return;
      const last = await this.#session.backend.getLines(
        this.#pane.stats.id,
        this.#pane.stats.lines - 1,
        1,
      );
      this.#pane.anchor = { line: 0, column: 0 };
      this.#pane.cursor = {
        line: this.#pane.stats.lines - 1,
        column: charLength(last[0] ?? ""),
      };
      await this.#session.refresh();
    });
  }

  copySelection(): Promise<void> {
    return this.#session.enqueue(async () => {
      const text = await this.#session.selectedText();
      if (text && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
      }
    });
  }

  cutSelection(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (this.#search.blockedByFilter()) return;
      this.#search.invalidateFind();
      const text = await this.#session.selectedText();
      if (text && navigator.clipboard) {
        await navigator.clipboard.writeText(text);
      }
      if (text) await this.#deleteSelection();
    });
  }

  paste(): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      if (navigator.clipboard?.readText) {
        const text = await navigator.clipboard.readText();
        if (text) {
          /* insertText enqueues behind this operation. */
          void this.insertText(text.replace(/\r\n/g, "\n"));
        }
      }
    });
  }

  mouseDown(pos: Pos, extend: boolean): Promise<void> {
    this.#lsp.closePopups();
    return this.#session.enqueue(async () => {
      this.#pane.anchor = extend && this.#pane.anchor ? this.#pane.anchor : { ...pos };
      this.#pane.cursor = pos;
      await this.#session.refresh();
    });
  }

  mouseDrag(pos: Pos): Promise<void> {
    return this.#session.enqueue(async () => {
      this.#pane.cursor = pos;
      await this.#session.refresh();
    });
  }

  mouseUp(): void {
    if (this.#pane.anchor && !this.#pane.selection) this.#pane.anchor = null;
  }

  scrollBy(deltaLines: number, groupId?: number): Promise<void> {
    return this.#session.enqueue(async () => {
      const pane =
        (groupId === undefined
          ? undefined
          : this.#groups.groupById(groupId)?.pane) ?? this.#pane;
      if (pane.isImage || !pane.stats) return;
      if (deltaLines < 0) this.#search.stopFollowTail(pane);
      pane.topLine = clamp(
        pane.topLine + deltaLines,
        0,
        Math.max(0, pane.viewRows - 1),
      );
      await this.#session.refresh("scroll", pane);
    });
  }

  scrollTo(topLine: number, groupId?: number): Promise<void> {
    return this.#session.enqueue(async () => {
      const pane =
        (groupId === undefined
          ? undefined
          : this.#groups.groupById(groupId)?.pane) ?? this.#pane;
      if (pane.isImage) return;
      if (topLine < pane.viewRows - pane.viewportLines) {
        this.#search.stopFollowTail(pane);
      }
      pane.topLine = topLine;
      await this.#session.refresh("scroll", pane);
    });
  }
}
