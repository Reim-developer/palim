<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";

  let { width }: { width: number } = $props();
</script>

<aside
  class="card side-panel right-panel"
  style:width="{width}px"
  hidden={!editor.rightOpen}
>
  <div class="panel-head">
    <span>Outline</span>
    <button
      class="icon-btn small"
      title="Hide outline"
      aria-label="Hide outline"
      onclick={() => editor.setRightOpen(false)}
    >
      <Icon name="close" />
    </button>
  </div>
  <div class="panel-body">
    {#if editor.stats && editor.stats.lines > 1000}
      <div class="panel-note">
        First 1,000 of {editor.stats.lines.toLocaleString()} lines.
      </div>
    {/if}
    {#if editor.outline.length === 0}
      <div class="panel-note">No Markdown headings or Rust definitions found.</div>
    {:else}
      {#each editor.outline as entry (entry.line + "-" + entry.label)}
        <button
          type="button"
          class="outline-row"
          style:padding-left="{6 + (entry.level - 1) * 14}px"
          onclick={() => void editor.goTo(entry.line, 0).then(focusEditor)}
        >
          <span class="kind" title={entry.kind === "§" ? "Heading" : "Definition"}>{entry.kind}</span>
          <span class="label" title={entry.label}>{entry.label}</span>
          <span class="where">{entry.line + 1}</span>
        </button>
      {/each}
    {/if}
  </div>
</aside>
