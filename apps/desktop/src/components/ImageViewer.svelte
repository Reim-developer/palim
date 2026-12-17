<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { editor } from "@/state/editor.svelte";

  /* Read-only raster view: fit by default, click toggles
   * actual size, buttons step zoom. Dimensions come from the
   * decoded image itself, size from the file bytes; each is
   * stated once, in the bar under the image. */

  let natural = $state<{ width: number; height: number } | null>(null);
  let decodeFailed = $state(false);
  /** Null fits the sheet; a number scales the natural size. */
  let scale = $state<number | null>(null);
  let shownFor = $state("");

  const dataUrl = $derived(editor.imageData?.dataUrl ?? "");

  $effect(() => {
    if (dataUrl !== shownFor) {
      shownFor = dataUrl;
      natural = null;
      decodeFailed = false;
      scale = null;
    }
  });

  function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
    return `${(bytes / 1024 / 1024).toFixed(1)} MiB`;
  }

  function stepZoom(factor: number): void {
    const current = scale ?? 1;
    scale = Math.min(8, Math.max(0.05, current * factor));
  }
</script>

<div class="image-viewer">
  {#if editor.imageError}
    <p class="image-note">{editor.imageError}</p>
  {:else if decodeFailed}
    <p class="image-note">
      {editor.stats?.name} could not be decoded as an image.
    </p>
  {:else if editor.imageData}
    <div class="image-scroll" class:fit={scale === null}>
      <!-- svelte-ignore a11y_click_events_have_key_events -->
      <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
      <img
        class="image-sheet"
        class:fit={scale === null}
        src={dataUrl}
        alt={editor.stats?.name ?? "Image"}
        style:width={scale !== null && natural
          ? `${Math.round(natural.width * scale)}px`
          : undefined}
        onclick={() => (scale = scale === null ? 1 : null)}
        onload={(event) => {
          const img = event.currentTarget as HTMLImageElement;
          natural = { width: img.naturalWidth, height: img.naturalHeight };
        }}
        onerror={() => (decodeFailed = true)}
      />
    </div>
    <div class="image-bar">
      <span class="image-meta">
        {#if natural}{natural.width} × {natural.height} ·{" "}{/if}{formatBytes(
          editor.imageData.bytes,
        )}
      </span>
      <span class="image-zoom">
        <button
          class="icon-btn small"
          title="Zoom out"
          aria-label="Zoom out"
          onclick={() => stepZoom(1 / 1.25)}
        >
          −
        </button>
        <button
          class="image-zoom-label"
          title="Fit to window"
          onclick={() => (scale = null)}
        >
          {scale === null ? "Fit" : `${Math.round(scale * 100)}%`}
        </button>
        <button
          class="icon-btn small"
          title="Zoom in"
          aria-label="Zoom in"
          onclick={() => stepZoom(1.25)}
        >
          +
        </button>
        <button
          class="image-zoom-label"
          title="Actual size"
          onclick={() => (scale = 1)}
        >
          100%
        </button>
      </span>
    </div>
  {:else}
    <p class="image-note">Loading image…</p>
  {/if}
</div>
