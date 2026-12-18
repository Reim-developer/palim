<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { branchActions } from "@/lib/git";
  import { git } from "@/state/git.svelte";

  /* Branch list with explicit create, switch, and delete.
   * Deleting asks for confirmation in place; switching is
   * refused backend-side when it would overwrite changes. */

  let { root }: { root: string } = $props();

  let newName = $state("");
  let checkout = $state(false);
  let confirmingDelete = $state<string | null>(null);

  async function create(): Promise<void> {
    const name = newName;
    if (name === "") return;
    if (await git.createBranch(root, name, checkout)) {
      newName = "";
      checkout = false;
    }
  }
</script>

<div class="tree-section">Branches</div>
{#each git.branches as branch (branch.name)}
  {@const actions = branchActions(branch)}
  <div class="git-row">
    <span class="git-entry git-branch-row" title={branch.tip ?? branch.name}>
      <span class="git-name">{branch.name}</span>
      {#if branch.current}
        <span class="git-dir">current</span>
      {:else if branch.upstream}
        <span class="git-dir">{branch.upstream}</span>
      {/if}
    </span>
    {#if confirmingDelete === branch.name}
      <button
        type="button"
        class="git-text-action danger"
        disabled={git.busy}
        onclick={() => {
          confirmingDelete = null;
          void git.deleteBranch(root, branch.name, !branch.merged);
        }}
        title={branch.merged
          ? `Delete ${branch.name}`
          : `${branch.name} has commits not merged into the current branch; deleting loses them`}
      >
        {branch.merged ? "Delete" : "Delete unmerged"}
      </button>
      <button
        type="button"
        class="git-text-action"
        onclick={() => (confirmingDelete = null)}
      >
        Keep
      </button>
    {:else}
      {#if actions.switchable}
        <button
          type="button"
          class="git-text-action"
          disabled={git.busy}
          title={`Switch to ${branch.name}`}
          onclick={() => void git.switchBranch(root, branch.name)}
        >
          Switch
        </button>
      {/if}
      {#if actions.deletable}
        <button
          type="button"
          class="git-text-action"
          disabled={git.busy}
          title={`Delete ${branch.name}`}
          onclick={() => (confirmingDelete = branch.name)}
        >
          Delete
        </button>
      {/if}
    {/if}
  </div>
{/each}
{#if git.branchesTruncated}
  <div class="git-note">More branches not shown</div>
{/if}
<div class="git-form">
  <input
    class="field-input"
    type="text"
    placeholder="New branch name"
    aria-label="New branch name"
    spellcheck="false"
    bind:value={newName}
    onkeydown={(event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        void create();
      }
      event.stopPropagation();
    }}
  />
  <label class="git-check">
    <input type="checkbox" bind:checked={checkout} />
    Switch to it
  </label>
  <button
    type="button"
    class="git-commit-btn"
    disabled={git.busy || newName === ""}
    onclick={() => void create()}
  >
    Create
  </button>
</div>
