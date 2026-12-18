<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { stashLabel } from "@/lib/git";
  import { git } from "@/state/git.svelte";

  /* Stash entries with explicit push, pop, and drop. Drop
   * asks for confirmation in place because it discards the
   * entry for good. */

  let { root }: { root: string } = $props();

  let message = $state("");
  let includeUntracked = $state(false);
  let keepIndex = $state(false);
  let confirmingDrop = $state<number | null>(null);

  async function push(): Promise<void> {
    if (await git.stashPush(root, message, includeUntracked, keepIndex)) {
      message = "";
      includeUntracked = false;
      keepIndex = false;
    }
  }
</script>

<div class="tree-section">Stash</div>
{#each git.stash as entry (entry.id)}
  <div class="git-row">
    <span class="git-entry git-branch-row" title={stashLabel(entry)}>
      <span class="git-name">stash@{"{"}{entry.index}{"}"}</span>
      <span class="git-dir">{entry.message}</span>
    </span>
    {#if confirmingDrop === entry.index}
      <button
        type="button"
        class="git-text-action danger"
        disabled={git.busy}
        onclick={() => {
          confirmingDrop = null;
          void git.stashDrop(root, entry.index);
        }}
      >
        Drop
      </button>
      <button
        type="button"
        class="git-text-action"
        onclick={() => (confirmingDrop = null)}
      >
        Keep
      </button>
    {:else}
      <button
        type="button"
        class="git-text-action"
        disabled={git.busy}
        title={`Apply ${stashLabel(entry)} and remove it`}
        onclick={() => void git.stashPop(root, entry.index)}
      >
        Pop
      </button>
      <button
        type="button"
        class="git-text-action"
        disabled={git.busy}
        title={`Discard ${stashLabel(entry)}`}
        onclick={() => (confirmingDrop = entry.index)}
      >
        Drop
      </button>
    {/if}
  </div>
{:else}
  <div class="git-note">No stash entries</div>
{/each}
<div class="git-form">
  <input
    class="field-input"
    type="text"
    placeholder="Stash message (optional)"
    aria-label="Stash message"
    spellcheck="false"
    bind:value={message}
    onkeydown={(event) => event.stopPropagation()}
  />
  <label class="git-check">
    <input type="checkbox" bind:checked={includeUntracked} />
    Include untracked
  </label>
  <label class="git-check">
    <input type="checkbox" bind:checked={keepIndex} />
    Keep staged changes
  </label>
  <button
    type="button"
    class="git-commit-btn"
    disabled={git.busy}
    onclick={() => void push()}
  >
    Stash changes
  </button>
</div>
