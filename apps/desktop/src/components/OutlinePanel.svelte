<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import SymbolIcon from "@/components/SymbolIcon.svelte";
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
    {#if editor.stats && editor.stats.lines > 10000}
      <div class="panel-note">
        First 10,000 of {editor.stats.lines.toLocaleString()} lines.
      </div>
    {/if}
    {#if editor.outline.length === 0}
      <div class="panel-note">
        {editor.isImage
          ? "Image document."
          : editor.outlineSupported
            ? "No definitions found."
            : "No tree-sitter grammar for this file type yet."}
      </div>
    {:else}
      {#each editor.outline as entry (entry.line + "-" + entry.label)}
        <button
          type="button"
          class="outline-row"
          style:padding-left="{6 + (entry.level - 1) * 14}px"
          aria-label={`${entry.kind} ${entry.label}, line ${entry.line + 1}`}
          onclick={() => void editor.goTo(entry.line, 0).then(focusEditor)}
        >
          <SymbolIcon kind={entry.kind} />
          <span class="label" title={entry.label}>{entry.label}</span>
          <span class="where">{entry.line + 1}</span>
        </button>
      {/each}
    {/if}
  </div>
</aside>
