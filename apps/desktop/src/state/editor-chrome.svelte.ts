/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { EditorGroups } from "@/state/editor-groups.svelte";
import type { EditorSession } from "@/state/editor-session.svelte";
import type { PaneView } from "@/state/pane.svelte";

export type PanelId =
  | "files"
  | "search"
  | "git"
  | "database"
  | "review"
  | "plugins"
  | "layers"
  | "settings";
export type Mode = "insert" | "normal";
export type EncodingMenuFocus = "encoding" | "eol";

/* Window chrome state: side panels, palette, menu bar, focus
 * mode, and the editing mode. Panel changes refresh the line
 * window because the editor surface resizes with them. */
interface EditorChromeDeps {
  session: EditorSession;
  groups: EditorGroups;
}

export class EditorChrome {
  #deps: EditorChromeDeps;

  panel = $state<PanelId>("files");
  leftOpen = $state(true);
  rightOpen = $state(false);
  focusMode = $state(false);
  paletteOpen = $state(false);
  /** A menu-bar dropdown is open; it owns the keyboard. */
  menuOpen = $state(false);
  encodingMenu = $state<EncodingMenuFocus | null>(null);
  mode = $state<Mode>("insert");
  /** Pending leader/sequence prefix, shown once in the status bar. */
  pendingKeys = $state("");

  constructor(deps: EditorChromeDeps) {
    this.#deps = deps;
  }

  get #session() {
    return this.#deps.session;
  }

  get #groups() {
    return this.#deps.groups;
  }

  get #pane(): PaneView {
    return this.#groups.pane;
  }

  /** Shows the Files panel without refreshing the surface:
   * workspace operations that reveal it refresh themselves. */
  revealFiles(): void {
    this.panel = "files";
    this.leftOpen = true;
  }

  showPanel(panel: PanelId): void {
    this.panel = panel;
    this.leftOpen = true;
    void this.#session.enqueue(() => this.#session.refresh());
  }

  togglePanel(panel: PanelId): void {
    if (this.leftOpen && this.panel === panel) {
      this.leftOpen = false;
      void this.#session.enqueue(() => this.#session.refresh());
    } else {
      this.showPanel(panel);
    }
  }

  hideLeftPanel(): void {
    this.leftOpen = false;
    void this.#session.enqueue(() => this.#session.refresh());
  }

  setRightOpen(open: boolean): void {
    this.rightOpen = open;
    void this.#session.enqueue(async () => {
      if (open && this.#pane.stats) {
        await this.#session.refreshOutlineLocked(this.#pane.stats);
      }
      await this.#session.refresh();
    });
  }

  toggleOutline(): void {
    this.setRightOpen(!this.rightOpen);
  }

  toggleFocusMode(): void {
    this.focusMode = !this.focusMode;
    void this.#session.enqueue(() => this.#session.refresh());
  }

  setMode(mode: Mode): void {
    this.mode = mode;
    this.pendingKeys = "";
    if (mode === "insert") this.#pane.selecting = false;
  }
}
