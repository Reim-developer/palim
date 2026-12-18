<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { untrack } from "svelte";
  import AgentSection from "@/components/AgentSection.svelte";
  import MergeSection from "@/components/MergeSection.svelte";
  import { editor } from "@/state/editor.svelte";
  import { review } from "@/state/review.svelte";

  /* Review panel: merge sessions and agent transactions.
   * Sessions live in the desktop backend and are listed
   * here whenever the panel opens. */

  $effect(() => {
    const visible = editor.leftOpen && editor.panel === "review";
    if (visible) untrack(() => void review.refresh());
  });
</script>

<div class="review-panel">
  {#if !review.available}
    <p class="panel-note">Merge and agent review need the desktop application.</p>
  {:else}
    {#if review.error !== null}
      <p class="database-error" role="alert">{review.error}</p>
    {:else if review.notice !== null}
      <p class="database-notice" role="status">{review.notice}</p>
    {/if}
    <MergeSection />
    <AgentSection />
  {/if}
</div>
