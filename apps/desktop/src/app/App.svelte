<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { onMount } from "svelte";
  import CommandPalette from "@/components/CommandPalette.svelte";
  import DocumentDialogs from "@/components/DocumentDialogs.svelte";
  import EditorGrid from "@/components/EditorGrid.svelte";
  import EncodingMenu from "@/components/EncodingMenu.svelte";
  import LeftPanel from "@/components/LeftPanel.svelte";
  import Notifications from "@/components/Notifications.svelte";
  import OutlinePanel from "@/components/OutlinePanel.svelte";
  import Rail from "@/components/Rail.svelte";
  import StatusBar from "@/components/StatusBar.svelte";
  import TerminalPanel from "@/components/TerminalPanel.svelte";
  import Toolbar from "@/components/Toolbar.svelte";
  import { onNativeFileDrop } from "@palim/editor-core";
  import { focusEditor } from "@/lib/dom";
  import { collectDroppedFiles, PALIM_PATHS_TYPE } from "@/lib/drop";
  import { clamp } from "@/lib/format";
  import { attachKeyboard } from "@/lib/keyboard";
  import { editor } from "@/state/editor.svelte";
  import { settings } from "@/state/settings.svelte";

  let leftWidth = $state(264);
  let dropActive = $state(false);
  let rightWidth = $state(240);

  onMount(() => {
    const detach = attachKeyboard();
    /* Desktop OS drag-and-drop carries real paths through
     * Tauri's webview event; HTML5 drop cannot see them. A
     * drop on a tree folder copies in, anywhere else opens. */
    let unlistenNative: (() => void) | null = null;
    if (editor.backendKind === "tauri") {
      void onNativeFileDrop((event) => {
        if (event.type === "enter" || event.type === "over") {
          dropActive = true;
        } else if (event.type === "leave") {
          dropActive = false;
        } else {
          dropActive = false;
          const ratio = window.devicePixelRatio || 1;
          const target = document.elementFromPoint(
            event.x / ratio,
            event.y / ratio,
          );
          const row = target?.closest<HTMLElement>("[data-tree-path]");
          const groupEl = target?.closest<HTMLElement>("[data-group-id]");
          const groupId = groupEl
            ? Number(groupEl.dataset.groupId)
            : undefined;
          if (row?.dataset.treeDir === "true" && row.dataset.treePath) {
            void editor.copyDroppedPaths(event.paths, row.dataset.treePath);
          } else {
            void editor
              .openDroppedPaths(event.paths, groupId)
              .then(focusEditor);
          }
        }
      }).then((unlisten) => {
        unlistenNative = unlisten;
      });
    }
    void editor
      .boot()
      .then(() => settings.load(editor.stats?.path ?? undefined))
      .then(focusEditor);
    return () => {
      detach();
      unlistenNative?.();
    };
  });

  function onWindowDragOver(event: DragEvent): void {
    const types = event.dataTransfer?.types ?? [];
    if (types.includes("Files") || types.includes(PALIM_PATHS_TYPE)) {
      event.preventDefault();
      dropActive = true;
    }
  }

  function onWindowDrop(event: DragEvent): void {
    dropActive = false;
    const internal = event.dataTransfer?.getData(PALIM_PATHS_TYPE);
    if (internal) {
      /* Drops on an editor group are handled by that group
       * (center opens there, an edge splits); anywhere else
       * opens in the focused group. */
      event.preventDefault();
      try {
        const paths = JSON.parse(internal) as string[];
        for (const path of paths) void editor.openPath(path).then(focusEditor);
      } catch {
        /* Malformed payload: nothing to open. */
      }
      return;
    }
    if (event.dataTransfer && event.dataTransfer.items.length > 0) {
      event.preventDefault();
      const target = document.elementFromPoint(event.clientX, event.clientY);
      const groupEl = target?.closest<HTMLElement>("[data-group-id]");
      const groupId = groupEl ? Number(groupEl.dataset.groupId) : undefined;
      void collectDroppedFiles(event.dataTransfer)
        .then((dropped) => editor.importDroppedFiles(null, dropped, groupId))
        .then(focusEditor);
    }
  }

  function startResize(side: "left" | "right", event: MouseEvent): void {
    event.preventDefault();
    const move = (moveEvent: MouseEvent): void => {
      if (side === "left") {
        leftWidth = clamp(moveEvent.clientX - 76, 180, 520);
      } else {
        rightWidth = clamp(window.innerWidth - 18 - moveEvent.clientX, 180, 520);
      }
    };
    const up = (): void => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="app"
  ondragover={onWindowDragOver}
  ondragleave={(event) => {
    if (event.target === event.currentTarget) dropActive = false;
  }}
  ondrop={onWindowDrop} class:focus={editor.focusMode} data-mode={editor.mode}>
  <Toolbar />
  <div class="workbench">
    <Rail />
    <LeftPanel width={leftWidth} />
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="resizer-x"
      title="Drag to resize"
      hidden={!editor.leftOpen}
      onmousedown={(event) => startResize("left", event)}
    ></div>
    <div class="editor-area">
      <div class="editor-grid-wrap">
        <EditorGrid node={editor.layout} />
      </div>
      <TerminalPanel />
    </div>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="resizer-x"
      title="Drag to resize"
      hidden={!editor.rightOpen}
      onmousedown={(event) => startResize("right", event)}
    ></div>
    <OutlinePanel width={rightWidth} />
  </div>
  <StatusBar />
  <EncodingMenu />
  <CommandPalette />
  <DocumentDialogs />
  <Notifications />
  {#if dropActive}
    <div class="drop-overlay">Drop to open</div>
  {/if}
</div>
