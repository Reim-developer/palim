<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import type { ImageEditOperation } from "@palim/editor-core";
  import { backend } from "@/lib/backend";
  import { editedCopyName, imageEditorPlugins } from "@/lib/plugins";
  import type { PaneView } from "@/state/pane.svelte";
  import { plugins } from "@/state/plugins.svelte";

  let { pane }: { pane: PaneView } = $props();

  /* Raster view: fit by default, click toggles actual
   * size, buttons step zoom. Deep header information
   * (format, dimensions, ICC, EXIF, structure) lives in the
   * info panel, parsed from the file bytes by editor-core.
   *
   * Editing runs through an installed plugin exporting
   * transform_image: the desktop core decodes the file,
   * the plugin transforms pixels, and the result shows as
   * a preview. The original file is never written; saving
   * writes a new PNG copy the user names. Without such a
   * plugin the bar says so instead of offering dead
   * controls, and the browser preview reports editing as
   * desktop-only. */

  let natural = $state<{ width: number; height: number } | null>(null);
  let decodeFailed = $state(false);
  /** Null fits the sheet; a number scales the natural size. */
  let scale = $state<number | null>(null);
  let shownFor = $state("");
  let infoOpen = $state(true);

  let edited = $state<{ documentId: number; dataUrl: string } | null>(null);
  let brightness = $state(0);
  let editBusy = $state(false);
  let editError = $state("");
  let savedPath = $state("");
  let selectedPluginId = $state<number | null>(null);

  const dataUrl = $derived(pane.imageData?.dataUrl ?? "");
  const info = $derived(pane.imageData?.info ?? null);
  const documentId = $derived(pane.stats?.id ?? null);
  const editors = $derived(imageEditorPlugins(plugins.installed));
  const editor = $derived(
    editors.find((plugin) => plugin.id === selectedPluginId) ??
      editors[0] ??
      null,
  );
  const shownUrl = $derived(
    edited !== null && edited.documentId === documentId
      ? edited.dataUrl
      : dataUrl,
  );

  $effect(() => {
    if (dataUrl !== shownFor) {
      shownFor = dataUrl;
      natural = null;
      decodeFailed = false;
      scale = null;
    }
  });

  $effect(() => {
    if (backend.kind === "tauri") void plugins.refresh();
  });

  $effect(() => {
    if (edited !== null && edited.documentId !== documentId) {
      const stale = edited.documentId;
      edited = null;
      brightness = 0;
      savedPath = "";
      editError = "";
      void backend.imageDiscardEdit(stale).catch(() => {});
    }
  });

  function stepZoom(factor: number): void {
    const current = scale ?? 1;
    scale = Math.min(8, Math.max(0.05, current * factor));
  }

  async function apply(
    operation: ImageEditOperation,
    amount: number,
  ): Promise<void> {
    if (documentId === null || editor === null || editBusy) return;
    editBusy = true;
    editError = "";
    savedPath = "";
    try {
      const result = await backend.imageApplyPlugin(
        documentId,
        editor.id,
        operation,
        amount,
      );
      edited = { documentId, dataUrl: result.dataUrl };
      if (operation !== "brightness") brightness = 0;
    } catch (error) {
      editError = String(error instanceof Error ? error.message : error);
    } finally {
      editBusy = false;
    }
  }

  async function stepBrightness(delta: number): Promise<void> {
    const next = Math.min(255, Math.max(-255, brightness + delta));
    if (next === brightness) return;
    brightness = next;
    if (next === 0) {
      await showOriginal();
      return;
    }
    await apply("brightness", next);
  }

  async function showOriginal(): Promise<void> {
    if (documentId === null || editBusy) return;
    editBusy = true;
    editError = "";
    try {
      await backend.imageDiscardEdit(documentId);
      edited = null;
      brightness = 0;
      savedPath = "";
    } catch (error) {
      editError = String(error instanceof Error ? error.message : error);
    } finally {
      editBusy = false;
    }
  }

  async function saveCopy(): Promise<void> {
    if (documentId === null || edited === null || editBusy) return;
    editBusy = true;
    editError = "";
    try {
      const path = await backend.pickSaveFile(
        editedCopyName(pane.stats?.name ?? "image.png"),
      );
      if (path === null) return;
      const saved = await backend.imageSaveEdit(documentId, path);
      savedPath = saved.path;
    } catch (error) {
      editError = String(error instanceof Error ? error.message : error);
    } finally {
      editBusy = false;
    }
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
          src={shownUrl}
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
    {#if editError}
      <p class="image-edit-error" role="alert">{editError}</p>
    {/if}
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
      <span class="image-edit">
        {#if backend.kind !== "tauri"}
          <span class="image-edit-note">
            Image editing is available in the desktop app
          </span>
        {:else if editor === null}
          <span class="image-edit-note">
            Install the image-editor plugin to edit
          </span>
        {:else}
          {#if editors.length > 1}
            <select
              class="image-edit-select"
              aria-label="Image plugin"
              value={editor.id}
              onchange={(event) =>
                (selectedPluginId = Number(
                  (event.currentTarget as HTMLSelectElement).value,
                ))}
            >
              {#each editors as plugin (plugin.id)}
                <option value={plugin.id}>{plugin.name}</option>
              {/each}
            </select>
          {/if}
          <button
            class="image-zoom-label"
            disabled={editBusy}
            onclick={() => void apply("grayscale", 0)}
          >
            Grayscale
          </button>
          <button
            class="image-zoom-label"
            disabled={editBusy}
            onclick={() => void apply("invert", 0)}
          >
            Invert
          </button>
          <button
            class="image-zoom-label"
            disabled={editBusy}
            onclick={() => void apply("flip_horizontal", 0)}
          >
            Flip H
          </button>
          <button
            class="image-zoom-label"
            disabled={editBusy}
            onclick={() => void apply("flip_vertical", 0)}
          >
            Flip V
          </button>
          <span class="image-zoom">
            <button
              class="icon-btn small"
              title="Darker"
              aria-label="Darker"
              disabled={editBusy}
              onclick={() => void stepBrightness(-16)}
            >
              −
            </button>
            <span class="image-edit-note">
              Brightness{brightness !== 0 ? ` ${brightness}` : ""}
            </span>
            <button
              class="icon-btn small"
              title="Brighter"
              aria-label="Brighter"
              disabled={editBusy}
              onclick={() => void stepBrightness(16)}
            >
              +
            </button>
          </span>
          {#if edited !== null}
            <button
              class="image-zoom-label"
              disabled={editBusy}
              onclick={() => void showOriginal()}
            >
              Original
            </button>
            <button
              class="image-zoom-label"
              disabled={editBusy || savedPath !== ""}
              title="Save the edited image as a new PNG file"
              onclick={() => void saveCopy()}
            >
              Save copy
            </button>
          {/if}
          {#if savedPath}
            <span class="image-edit-note">Saved {savedPath}</span>
          {/if}
        {/if}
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
