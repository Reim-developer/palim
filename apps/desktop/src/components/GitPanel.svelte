<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { untrack } from "svelte";
  import GitBranches from "@/components/GitBranches.svelte";
  import GitRemotes from "@/components/GitRemotes.svelte";
  import GitStash from "@/components/GitStash.svelte";
  import Icon from "@/components/Icon.svelte";
  import type { GitEntry } from "@palim/editor-core";
  import {
    branchParts,
    canCommit,
    diffPrefix,
    kindBadge,
    kindLabel,
    splitPath,
    stagedEntries,
    unstagedEntries,
  } from "@/lib/git";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import { git } from "@/state/git.svelte";

  /* Git panel: branch, staged and unstaged changes, one file's
   * diff, and explicit stage / unstage / commit actions.
   * Status refreshes when the panel opens, when the workspace
   * changes under it, after every action, and on the refresh
   * button -- never on a timer. */

  const root = $derived(editor.workspacePath || null);
  const status = $derived(git.status);
  const branch = $derived(status ? branchParts(status) : null);
  const staged = $derived(status ? stagedEntries(status.entries) : []);
  const unstaged = $derived(status ? unstagedEntries(status.entries) : []);
  const commitReady = $derived(canCommit(status, git.message) && !git.busy);

  $effect(() => {
    const visible = editor.leftOpen && editor.panel === "git";
    const folder = root;
    if (visible && folder) {
      untrack(() => void git.refresh(folder));
    }
  });

  function entryTitle(entry: GitEntry, stagedSide: boolean): string {
    const kind = stagedSide ? entry.staged : entry.unstaged;
    const rename = entry.oldPath ? ` (was ${entry.oldPath})` : "";
    return `${entry.path}${rename} -- ${kind ? kindLabel(kind) : ""}`;
  }

  function onRowsKeyDown(event: KeyboardEvent): void {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const rows = [
      ...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(
        "[data-git-row]",
      ),
    ];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at === -1) return;
    event.preventDefault();
    rows[
      Math.min(
        rows.length - 1,
        Math.max(0, at + (event.key === "ArrowDown" ? 1 : -1)),
      )
    ]?.focus();
  }
</script>

{#snippet entryRow(entry: GitEntry, stagedSide: boolean)}
  {@const kind = stagedSide ? entry.staged : entry.unstaged}
  {@const parts = splitPath(entry.path)}
  <div
    class="git-row"
    class:selected={git.selected?.path === entry.path &&
      git.selected?.staged === stagedSide}
  >
    <button
      type="button"
      class="git-entry"
      data-git-row
      title={entryTitle(entry, stagedSide)}
      onclick={() => root && void git.select(root, entry, stagedSide)}
    >
      {#if kind}
        <span class="git-badge kind-{kind}" aria-label={kindLabel(kind)}>
          {kindBadge(kind)}
        </span>
      {/if}
      <span class="git-name">{parts.name}</span>
      {#if entry.oldPath}
        <span class="git-dir">was {splitPath(entry.oldPath).name}</span>
      {:else if parts.directory}
        <span class="git-dir">{parts.directory}</span>
      {/if}
    </button>
    <button
      type="button"
      class="git-action"
      disabled={git.busy ||
        entry.lossyPath ||
        (stagedSide && kind === "conflicted")}
      title={entry.lossyPath
        ? "This file name is not valid UTF-8, so it cannot be staged here"
        : kind === "conflicted"
          ? stagedSide
            ? "Resolve the conflicts before unstaging"
            : `Mark ${entry.path} resolved`
          : stagedSide
            ? `Unstage ${entry.path}`
            : `Stage ${entry.path}`}
      aria-label={stagedSide ? `Unstage ${entry.path}` : `Stage ${entry.path}`}
      onclick={() =>
        root &&
        void (stagedSide ? git.unstage(root, entry) : git.stage(root, entry))}
    >
      {stagedSide ? "−" : "+"}
    </button>
  </div>
{/snippet}

<div class="git-panel">
  {#if root === null}
    <div class="tree-section tree-empty">
      {editor.workspacePath === ""
        ? "Git is available in the desktop app"
        : "No folder opened"}
    </div>
  {:else if status === null}
    {#if git.error}
      <div class="git-error" role="alert">{git.error}</div>
      <div class="git-note">
        <button
          type="button"
          class="git-commit-btn"
          onclick={() => root && void git.refresh(root)}
        >
          Retry
        </button>
      </div>
    {:else}
      <div class="git-note" role="status">Reading repository…</div>
    {/if}
  {:else if status.state === "not-repository"}
    <div class="git-note">This folder is not in a Git repository</div>
  {:else if status.state === "unavailable"}
    <div class="git-note">{status.message}</div>
  {:else}
    <div class="git-branch">
      <Icon name="git" class="git-branch-icon" />
      <span class="git-branch-name" title={branch?.name}>{branch?.name}</span>
      {#if branch?.upstream}
        <span class="git-upstream" title="Upstream">{branch.upstream}</span>
      {/if}
      {#if branch?.distance}
        <span class="git-distance">{branch.distance}</span>
      {/if}
      <button
        type="button"
        class="icon-btn small git-refresh"
        title="Refresh"
        aria-label="Refresh Git status"
        disabled={git.busy}
        onclick={() => root && void git.refresh(root)}
      >
        <Icon name="refresh" />
      </button>
    </div>

    {#if status.operation}
      <div class="git-operation" role="status">
        {status.operation} in progress{#if status.conflictedTotal > 0}
          · {status.conflictedTotal} conflicted{/if}
      </div>
    {/if}
    {#if git.error}
      <div class="git-error" role="alert">{git.error}</div>
    {:else if git.notice}
      <div class="git-notice" role="status">{git.notice}</div>
    {/if}

    <div class="git-commit">
      <input
        class="field-input git-message"
        type="text"
        placeholder="Commit message"
        aria-label="Commit message"
        spellcheck="false"
        bind:value={git.message}
        onkeydown={(event) => {
          if (event.key === "Enter" && commitReady && root) {
            event.preventDefault();
            void git.commit(root);
          } else if (event.key === "Escape") {
            event.preventDefault();
            focusEditor();
          }
          event.stopPropagation();
        }}
      />
      <button
        type="button"
        class="git-commit-btn"
        disabled={!commitReady}
        title={status.stagedTotal === 0 && status.operation !== "merge"
          ? "Stage a file first"
          : "Commit the staged changes"}
        onclick={() => root && void git.commit(root)}
      >
        Commit
      </button>
    </div>

    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="git-lists" onkeydown={onRowsKeyDown}>
      {#if staged.length > 0}
        <div class="tree-section">
          Staged <span class="git-count">{status.stagedTotal}</span>
        </div>
        {#each staged as entry (entry.path)}
          {@render entryRow(entry, true)}
        {/each}
      {/if}
      {#if unstaged.length > 0}
        <div class="tree-section">
          Changes
          <span class="git-count">
            {status.unstagedTotal + status.untrackedTotal}
          </span>
        </div>
        {#each unstaged as entry (entry.path)}
          {@render entryRow(entry, false)}
        {/each}
      {/if}
      {#if staged.length === 0 && unstaged.length === 0}
        <div class="git-note">No changes</div>
      {/if}
      {#if status.truncated}
        <div class="git-note">More changed files not shown</div>
      {/if}
    </div>

    {#if root}
      <GitBranches {root} />
      <GitStash {root} />
      <GitRemotes {root} />
    {/if}

    {#if git.selected}
      <div class="git-diff">
        <div class="git-diff-head">
          <span class="git-diff-path" title={git.selected.path}>
            {splitPath(git.selected.path).name}
          </span>
          <span class="git-diff-side">
            {git.selected.staged ? "staged" : "unstaged"}
          </span>
          <button
            type="button"
            class="icon-btn small"
            title="Close diff"
            aria-label="Close diff"
            onclick={() => git.closeDiff()}
          >
            <Icon name="close" />
          </button>
        </div>
        {#if git.diff === null}
          <div class="git-note">Reading diff…</div>
        {:else if git.diff.binary}
          <div class="git-note">Binary file</div>
        {:else}
          <div class="git-diff-body">
            {#each git.diff.lines as line, index (index)}
              <div class="git-line kind-{line.kind}">
                <span class="git-prefix">{diffPrefix(line.kind)}</span>{line.text}
              </div>
            {/each}
            {#if git.diff.truncated}
              <div class="git-note">Diff truncated</div>
            {/if}
          </div>
        {/if}
      </div>
    {/if}
  {/if}
</div>
