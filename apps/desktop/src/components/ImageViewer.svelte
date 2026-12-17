<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import type { PaneView } from "@/state/pane.svelte";

  let { pane }: { pane: PaneView } = $props();

  /* Read-only raster view: fit by default, click toggles
   * actual size, buttons step zoom. Deep header information
   * (format, dimensions, ICC, EXIF, structure) lives in the
   * info panel, parsed from the file bytes by editor-core;
   * the bar carries controls only, no caption text. */

  let natural = $state<{ width: number; height: number } | null>(null);
  let decodeFailed = $state(false);
  /** Null fits the sheet; a number scales the natural size. */
  let scale = $state<number | null>(null);
  let shownFor = $state("");
  let infoOpen = $state(true);

  const dataUrl = $derived(pane.imageData?.dataUrl ?? "");
  const info = $derived(pane.imageData?.info ?? null);

  $effect(() => {
    if (dataUrl !== shownFor) {
      shownFor = dataUrl;
      natural = null;
      decodeFailed = false;
      scale = null;
    }
  });

  function stepZoom(factor: number): void {
    const current = scale ?? 1;
    scale = Math.min(8, Math.max(0.05, current * factor));
  }
</script>

<div class="image-viewer">
  {#if pane.imageError}
    <p class="image-note">{pane.imageError}</p>
  {:else if decodeFailed}
    <p class="image-note">
      {pane.stats?.name} could not be decoded as an image.
    </p>
  {:else if pane.imageData}
    <div class="image-main">
      <div class="image-scroll" class:fit={scale === null}>
        <!-- svelte-ignore a11y_click_events_have_key_events -->
        <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
        <img
          class="image-sheet"
          class:fit={scale === null}
          src={dataUrl}
          alt={pane.stats?.name ?? "Image"}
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
      {#if infoOpen && info}
        <aside class="image-info" aria-label="Image information">
          {#each info.sections as section (section.title)}
            <section class="image-info-section">
              <h3>{section.title}</h3>
              <dl>
                {#each section.rows as row (row.label + row.value)}
                  <div class="image-info-row">
                    <dt>{row.label}</dt>
                    <dd>{row.value}</dd>
                  </div>
                {/each}
              </dl>
            </section>
          {/each}
        </aside>
      {/if}
    </div>
    <div class="image-bar">
      <button
        class="image-zoom-label"
        class:active={infoOpen}
        title="Toggle image information"
        aria-pressed={infoOpen}
        onclick={() => (infoOpen = !infoOpen)}
      >
        Info
      </button>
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
