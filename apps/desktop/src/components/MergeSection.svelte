<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import type { MergeSegment } from "@palim/editor-core";
  import { resolutionsComplete } from "@/lib/review";
  import { editor } from "@/state/editor.svelte";
  import { review } from "@/state/review.svelte";

  /* Merge review: the active document is ours; base and
   * theirs are files the user names. Each conflict is
   * resolved by an explicit choice; Apply sends the choices
   * and the backend applies the exact text through a
   * verified transaction. */

  let basePath = $state("");
  let theirsPath = $state("");
  let unit = $state<"line" | "block">("line");
  let customText = $state<Record<string, string>>({});

  const documentId = $derived(editor.stats?.id ?? null);
  const ready = $derived(
    documentId !== null && basePath !== "" && theirsPath !== "",
  );

  async function pick(which: "base" | "theirs"): Promise<void> {
    const path = await review.pickPath();
    if (path === null) return;
    if (which === "base") basePath = path;
    else theirsPath = path;
  }

  async function start(): Promise<void> {
    if (documentId === null) return;
    if (
      await review.startMerge(
        documentId,
        basePath,
        theirsPath,
        unit,
      )
    ) {
      basePath = "";
      theirsPath = "";
    }
  }

  function sideLabel(
    segment: Extract<MergeSegment, { kind: "conflict" }>,
    side: "base" | "ours" | "theirs",
  ): string {
    const truncated =
      side === "base"
        ? segment.baseTruncated
        : side === "ours"
          ? segment.oursTruncated
          : segment.theirsTruncated;
    const bytes =
      side === "base"
        ? segment.baseBytes
        : side === "ours"
          ? segment.oursBytes
          : segment.theirsBytes;
    return truncated ? `${side} (${bytes} bytes, preview)` : side;
  }
</script>

<div class="tree-section">Merge</div>
{#if documentId === null}
  <p class="panel-note">Open a document to merge into it.</p>
{:else}
  <p class="panel-note">
    Merge into {editor.stats?.name}: choose the common ancestor
    (base) and the incoming version (theirs).
  </p>
  <div class="git-form">
    <div class="git-form-row">
      <input
        class="field-input"
        type="text"
        placeholder="Base file path"
        aria-label="Base file path"
        spellcheck="false"
        bind:value={basePath}
        onkeydown={(event) => event.stopPropagation()}
      />
      <button
        type="button"
        class="git-commit-btn"
        onclick={() => void pick("base")}
      >
        Pick
      </button>
    </div>
    <div class="git-form-row">
      <input
        class="field-input"
        type="text"
        placeholder="Theirs file path"
        aria-label="Theirs file path"
        spellcheck="false"
        bind:value={theirsPath}
        onkeydown={(event) => event.stopPropagation()}
      />
      <button
        type="button"
        class="git-commit-btn"
        onclick={() => void pick("theirs")}
      >
        Pick
      </button>
    </div>
    <label class="git-field">
      Merge unit
      <select class="field-input" bind:value={unit}>
        <option value="line">Line</option>
        <option value="block">Block (blank-line separated)</option>
      </select>
    </label>
    <button
      type="button"
      class="git-commit-btn"
      disabled={review.busy || !ready}
      onclick={() => void start()}
    >
      Start merge review
    </button>
  </div>
{/if}

{#each review.merges as merge (merge.id)}
  {@const choices = review.choices[merge.id] ?? []}
  <div class="review-card">
    <div class="review-card-head">
      <span>
        {merge.documentName}: base {merge.baseName}, theirs
        {merge.theirsName}
      </span>
    </div>
    {#if merge.segmentsTruncated}
      <p class="panel-note">
        Showing {merge.segments.length} of {merge.segmentsTotal} segments;
        every conflict is shown.
      </p>
    {/if}
    {#each merge.segments as segment, segmentIndex (segmentIndex)}
      {#if segment.kind === "stable"}
        {#if segment.text !== ""}
          <pre class="review-stable">{segment.text}{segment.truncated
              ? `\n... (${segment.bytes} bytes total)`
              : ""}</pre>
        {/if}
      {:else}
        {@const choice = choices[segment.index] ?? null}
        <fieldset class="review-conflict">
          <legend>Conflict {segment.index + 1} of {merge.conflicts}</legend>
          {#each ["ours", "theirs", "base"] as side (side)}
            {@const text =
              side === "ours"
                ? segment.ours
                : side === "theirs"
                  ? segment.theirs
                  : segment.base}
            <label class="review-choice">
              <input
                type="radio"
                name="merge-{merge.id}-{segment.index}"
                checked={choice?.kind === side}
                onchange={() =>
                  review.choose(merge.id, segment.index, {
                    kind: side as "ours" | "theirs" | "base",
                  })}
              />
              <span>{sideLabel(segment, side as "base" | "ours" | "theirs")}</span>
            </label>
            <pre class="review-side">{text === "" ? "(empty)" : text}</pre>
          {/each}
          <label class="review-choice">
            <input
              type="radio"
              name="merge-{merge.id}-{segment.index}"
              checked={choice?.kind === "custom"}
              onchange={() =>
                review.choose(merge.id, segment.index, {
                  kind: "custom",
                  custom: customText[`${merge.id}:${segment.index}`] ?? "",
                })}
            />
            <span>Custom text</span>
          </label>
          <textarea
            class="field-input review-custom"
            rows="3"
            aria-label="Custom resolution for conflict {segment.index + 1}"
            value={customText[`${merge.id}:${segment.index}`] ?? ""}
            oninput={(event) => {
              const value = event.currentTarget.value;
              customText[`${merge.id}:${segment.index}`] = value;
              if (choice?.kind === "custom") {
                review.choose(merge.id, segment.index, {
                  kind: "custom",
                  custom: value,
                });
              }
            }}
            onkeydown={(event) => event.stopPropagation()}
          ></textarea>
        </fieldset>
      {/if}
    {/each}
    <div class="git-form-row">
      <button
        type="button"
        class="git-commit-btn"
        disabled={review.busy ||
          !resolutionsComplete(merge.conflicts, choices)}
        title={resolutionsComplete(merge.conflicts, choices)
          ? "Apply the resolved merge"
          : "Choose a resolution for every conflict"}
        onclick={() =>
          void review.applyMerge(merge.id, (stats) =>
            editor.acceptExternalStats(stats),
          )}
      >
        Apply merge
      </button>
      <button
        type="button"
        class="git-commit-btn"
        disabled={review.busy}
        onclick={() => void review.discardMerge(merge.id)}
      >
        Discard
      </button>
    </div>
  </div>
{/each}
