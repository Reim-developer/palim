<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import EditorSurface from "@/components/EditorSurface.svelte";
  import type { LayoutNode } from "@/lib/groups";
  import { editor } from "@/state/editor.svelte";

  /* The editor grid: the layout tree rendered recursively. A
   * split divides its area by ratio; the sash between halves
   * drags to resize and double-clicks back to even. */

  let { node }: { node: LayoutNode } = $props();

  function startSashDrag(
    event: MouseEvent,
    splitId: number,
    orientation: "row" | "column",
  ): void {
    event.preventDefault();
    const sash = event.currentTarget as HTMLElement;
    const container = sash.parentElement;
    if (!container) return;
    const rect = container.getBoundingClientRect();
    const move = (moveEvent: MouseEvent): void => {
      const ratio =
        orientation === "row"
          ? (moveEvent.clientX - rect.left) / rect.width
          : (moveEvent.clientY - rect.top) / rect.height;
      editor.setSplitRatio(splitId, ratio);
    };
    const up = (): void => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }
</script>

{#snippet render(current: LayoutNode)}
  {#if current.kind === "group"}
    <EditorSurface groupId={current.groupId} />
  {:else}
    <div
      class="editor-split"
      class:row={current.orientation === "row"}
      class:column={current.orientation === "column"}
    >
      <div
        class="editor-split-half"
        style:flex="{current.ratio} 1 0"
      >
        {@render render(current.first)}
      </div>
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="editor-sash"
        class:row={current.orientation === "row"}
        class:column={current.orientation === "column"}
        title="Drag to resize, double-click to even out"
        onmousedown={(event) =>
          startSashDrag(event, current.id, current.orientation)}
        ondblclick={() => editor.setSplitRatio(current.id, 0.5)}
      ></div>
      <div
        class="editor-split-half"
        style:flex="{1 - current.ratio} 1 0"
      >
        {@render render(current.second)}
      </div>
    </div>
  {/if}
{/snippet}

{@render render(node)}
