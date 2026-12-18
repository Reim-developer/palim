/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type { GitDiff, GitEntry, GitStatus } from "@palim/editor-core";
import { backend } from "@/lib/backend";
import { entryPaths } from "@/lib/git";

/* Git panel state. The panel passes the workspace folder to
 * every call; entry paths are repository-relative, exactly as
 * the backend reported them. Mutations are explicit button
 * actions -- stage, unstage, commit -- and each one refreshes
 * status afterward so the panel never shows a stale index.
 * Errors and the commit confirmation live here, shown once in
 * the panel, not repeated as notifications. */

export interface GitSelection {
  path: string;
  staged: boolean;
}

class GitStore {
  status = $state<GitStatus | null>(null);
  diff = $state<GitDiff | null>(null);
  selected = $state<GitSelection | null>(null);
  /** Commit message draft; survives panel switches. */
  message = $state("");
  busy = $state(false);
  error = $state("");
  notice = $state("");
  #root: string | null = null;
  #statusSequence = 0;
  #diffSequence = 0;

  async refresh(root: string): Promise<void> {
    const sequence = ++this.#statusSequence;
    if (this.#root !== root) {
      this.#root = root;
      this.status = null;
      this.diff = null;
      this.selected = null;
      this.notice = "";
    }
    this.busy = true;
    try {
      const status = await backend.gitStatus(root);
      if (sequence !== this.#statusSequence) return;
      this.status = status;
      this.error = "";
      this.#dropStaleSelection();
    } catch (error) {
      if (sequence === this.#statusSequence) this.error = String(error);
    } finally {
      if (sequence === this.#statusSequence) this.busy = false;
    }
  }

  async select(root: string, entry: GitEntry, staged: boolean): Promise<void> {
    this.selected = { path: entry.path, staged };
    this.diff = null;
    if (entry.lossyPath) return;
    const sequence = ++this.#diffSequence;
    try {
      const diff = await backend.gitDiff(root, entry.path, staged);
      if (sequence !== this.#diffSequence) return;
      this.diff = diff;
      this.error = "";
    } catch (error) {
      if (sequence === this.#diffSequence) this.error = String(error);
    }
  }

  closeDiff(): void {
    this.#diffSequence += 1;
    this.selected = null;
    this.diff = null;
  }

  async stage(root: string, entry: GitEntry): Promise<void> {
    await this.#act(root, () => backend.gitStage(root, entryPaths(entry)));
    await this.#reselect(root, entry.path, true);
  }

  async unstage(root: string, entry: GitEntry): Promise<void> {
    await this.#act(root, () => backend.gitUnstage(root, entryPaths(entry)));
    await this.#reselect(root, entry.path, false);
  }

  async commit(root: string): Promise<void> {
    const message = this.message;
    let shortId = "";
    const done = await this.#act(root, async () => {
      shortId = (await backend.gitCommit(root, message)).shortId;
    });
    if (done) {
      this.message = "";
      this.notice = `Committed ${shortId}`;
      this.closeDiff();
    }
  }

  /** Runs one explicit mutation, then refreshes. Returns
   * whether it succeeded; the error is shown in the panel. */
  async #act(root: string, action: () => Promise<void>): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    this.notice = "";
    try {
      await action();
      this.error = "";
      return true;
    } catch (error) {
      this.error = String(error);
      return false;
    } finally {
      this.busy = false;
      await this.refresh(root);
    }
  }

  /** After staging or unstaging, follow the file to the side
   * it moved to so its diff stays open. */
  async #reselect(root: string, path: string, staged: boolean): Promise<void> {
    const entry = this.status?.entries.find((known) => known.path === path);
    if (!entry) {
      this.closeDiff();
      return;
    }
    if ((staged ? entry.staged : entry.unstaged) !== null) {
      await this.select(root, entry, staged);
    } else if (this.selected?.path === path) {
      this.closeDiff();
    }
  }

  #dropStaleSelection(): void {
    if (!this.selected || !this.status) return;
    const entry = this.status.entries.find(
      (known) => known.path === this.selected?.path,
    );
    const side = this.selected.staged ? entry?.staged : entry?.unstaged;
    if (!entry || side === null || side === undefined) {
      this.#diffSequence += 1;
      this.selected = null;
      this.diff = null;
    }
  }
}

export const git = new GitStore();
