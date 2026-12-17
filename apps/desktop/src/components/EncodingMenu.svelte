<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { ENCODING_NAMES } from "@/lib/backend";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";

  let menuEl: HTMLDivElement | undefined = $state(undefined);
  const open = $derived(editor.encodingMenu !== null && editor.stats !== null);

  $effect(() => {
    if (!open) return;
    const onMouseDown = (event: MouseEvent): void => {
      const target = event.target;
      if (
        target instanceof Element &&
        !menuEl?.contains(target) &&
        !target.closest(".status-btn")
      ) {
        editor.encodingMenu = null;
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  });

  function run(action: Promise<void>): void {
    void action.then(focusEditor);
  }
</script>

<!-- Encoding / line-ending menu, opened from the status bar. The
     current choice carries the tick; nothing else repeats it. -->
{#if open && editor.stats}
  {@const stats = editor.stats}
  <div class="encoding-menu" bind:this={menuEl}>
    {#if stats.decodeErrors && editor.encodingMenu === "encoding"}
      <div class="encoding-note">
        Invalid sequences were replaced. Reopen with the right encoding to
        recover them.
      </div>
    {/if}

    {#snippet encodingSections()}
      <div class="encoding-section">Convert on save</div>
      {#each ENCODING_NAMES as encoding (encoding)}
        <button
          class="encoding-row"
          onclick={() => run(editor.applyEncoding(encoding, "convert"))}
        >
          <span class="check">{encoding === stats.encoding ? "✓" : ""}</span>
          <span>{encoding}</span>
        </button>
      {/each}
      <div class="encoding-section">
        Reopen with encoding (discards unsaved edits)
      </div>
      {#each ENCODING_NAMES as encoding (encoding)}
        <button
          class="encoding-row"
          disabled={stats.path === null}
          title={stats.path === null
            ? "Save the document first"
            : undefined}
          onclick={() => run(editor.applyEncoding(encoding, "reopen"))}
        >
          <span class="check"></span>
          <span>{encoding}</span>
        </button>
      {/each}
    {/snippet}

    {#snippet eolSection()}
      <div class="encoding-section">Line ending (convert on save)</div>
      {#each ["LF", "CRLF"] as eol (eol)}
        <button
          class="encoding-row"
          onclick={() => run(editor.applyLineEnding(eol))}
        >
          <span class="check">{eol === stats.lineEnding ? "✓" : ""}</span>
          <span>{eol}</span>
        </button>
      {/each}
    {/snippet}

    {#if editor.encodingMenu === "eol"}
      {@render eolSection()}
      {@render encodingSections()}
    {:else}
      {@render encodingSections()}
      {@render eolSection()}
    {/if}
  </div>
{/if}
