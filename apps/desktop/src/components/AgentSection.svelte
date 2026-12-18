<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { editor } from "@/state/editor.svelte";
  import { review } from "@/state/review.svelte";

  /* Agent transactions: paste a proposal, see whether it
   * validates against the active document, approve or
   * discard it, and roll applied transactions back. Nothing
   * applies without the approve action. */

  let proposalText = $state("");
  const documentId = $derived(editor.stats?.id ?? null);

  async function propose(): Promise<void> {
    if (documentId === null) return;
    if (await review.propose(documentId, proposalText)) {
      proposalText = "";
    }
  }
</script>

<div class="tree-section">Agent transactions</div>
{#if documentId === null}
  <p class="panel-note">Open a document to review proposals for it.</p>
{:else}
  <p class="panel-note">
    Paste a proposal for {editor.stats?.name} as JSON:
    edits with byte ranges, expected text, and replacements.
  </p>
  <div class="git-form">
    <textarea
      class="field-input review-custom"
      rows="5"
      placeholder={'{"title":"...","edits":[{"start":0,"end":0,"expected":"","replacement":"..."}]}'}
      aria-label="Agent proposal JSON"
      spellcheck="false"
      bind:value={proposalText}
      onkeydown={(event) => event.stopPropagation()}
    ></textarea>
    <button
      type="button"
      class="git-commit-btn"
      disabled={review.busy || proposalText.trim() === ""}
      onclick={() => void propose()}
    >
      Review proposal
    </button>
  </div>
{/if}

{#each review.proposals as proposal (proposal.id)}
  <div class="review-card">
    <div class="review-card-head">
      <span>{proposal.title} on {proposal.documentName}</span>
    </div>
    {#each proposal.failures as failure (failure)}
      <p class="database-error" role="alert">{failure}</p>
    {/each}
    {#each proposal.edits as edit, index (index)}
      <div class="review-edit">
        <span class="git-dir">Edit {index + 1}</span>
        <pre class="review-side review-expected">{edit.expected === ""
            ? "(insert)"
            : edit.expected}{edit.expectedTruncated ? "..." : ""}</pre>
        <pre class="review-side review-replacement">{edit.replacement ===
          ""
            ? "(delete)"
            : edit.replacement}{edit.replacementTruncated ? "..." : ""}</pre>
      </div>
    {/each}
    <div class="git-form-row">
      <button
        type="button"
        class="git-commit-btn"
        disabled={review.busy || !proposal.valid}
        title={proposal.valid
          ? "Apply this proposal"
          : "The proposal does not match the document"}
        onclick={() =>
          void review.applyProposal(proposal.id, (stats) =>
            editor.acceptExternalStats(stats),
          )}
      >
        Approve and apply
      </button>
      <button
        type="button"
        class="git-commit-btn"
        disabled={review.busy}
        onclick={() => void review.discardProposal(proposal.id)}
      >
        Discard
      </button>
    </div>
  </div>
{/each}

{#if review.applied.length > 0}
  <div class="tree-section">Applied</div>
  {#each review.applied as applied (applied.id)}
    <div class="git-row">
      <span class="git-entry git-branch-row">
        <span class="git-name">{applied.title}</span>
        <span class="git-dir">
          {applied.documentName}, {applied.editCount} edit{applied.editCount ===
          1
            ? ""
            : "s"}
        </span>
      </span>
      <button
        type="button"
        class="git-text-action"
        disabled={review.busy}
        title="Roll this transaction back; refused if the document moved on"
        onclick={() =>
          void review.rollback(applied.id, (stats) =>
            editor.acceptExternalStats(stats),
          )}
      >
        Roll back
      </button>
      <button
        type="button"
        class="git-text-action"
        disabled={review.busy}
        title="Give up rolling this transaction back"
        onclick={() => void review.discardApplied(applied.id)}
      >
        Discard
      </button>
    </div>
  {/each}
{/if}
