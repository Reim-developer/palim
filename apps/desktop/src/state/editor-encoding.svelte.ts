/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { EditorChrome } from "@/state/editor-chrome.svelte";
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSearch } from "@/state/editor-search.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { PaneView } from "@/state/pane.svelte";

/* Encoding and line-ending conversion for the focused document.
 * Reopening with another encoding discards unsaved edits, so a
 * dirty document asks first through pendingEncodingReopen. */
interface EditorEncodingDeps {
  session: EditorSession;
  groups: EditorGroups;
  chrome: EditorChrome;
  search: EditorSearch;
}

export class EditorEncoding {
  #deps: EditorEncodingDeps;

  /** Encoding reopen awaiting confirmation, because it
   * discards unsaved edits. */
  pendingEncodingReopen = $state<string | null>(null);

  constructor(deps: EditorEncodingDeps) {
    this.#deps = deps;
  }

  get #chrome() {
    return this.#deps.chrome;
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

  applyEncoding(
    encoding: string,
    mode: "convert" | "reopen",
  ): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      this.#search.invalidateFind();
      this.#chrome.encodingMenu = null;
      if (mode === "reopen" && this.#pane.stats?.dirty) {
        /* In-app confirmation, not a native dialog: the choice
         * is made in DocumentDialogs and resumes here. */
        this.pendingEncodingReopen = encoding;
        return;
      }
      if (!this.#pane.stats) return;
      await this.#session.applyStats(
        await this.#session.backend.setEncoding(this.#pane.stats.id, encoding, mode),
      );
    });
  }

  confirmEncodingReopen(): Promise<void> {
    const encoding = this.pendingEncodingReopen;
    this.pendingEncodingReopen = null;
    if (!encoding) return Promise.resolve();
    return this.#session.enqueue(async () => {
      if (!this.#pane.stats) return;
      await this.#session.applyStats(
        await this.#session.backend.setEncoding(
          this.#pane.stats.id,
          encoding,
          "reopen",
        ),
      );
    });
  }

  cancelEncodingReopen(): void {
    this.pendingEncodingReopen = null;
  }

  applyLineEnding(lineEnding: string): Promise<void> {
    return this.#session.enqueue(async () => {
      if (this.#pane.isImage) return;
      this.#chrome.encodingMenu = null;
      if (!this.#pane.stats) return;
      await this.#session.applyStats(
        await this.#session.backend.setLineEnding(this.#pane.stats.id, lineEnding),
      );
    });
  }
}
