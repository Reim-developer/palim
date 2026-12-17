<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { onMount } from "svelte";
  import CommandPalette from "@/components/CommandPalette.svelte";
  import DocumentDialogs from "@/components/DocumentDialogs.svelte";
  import EditorSurface from "@/components/EditorSurface.svelte";
  import EncodingMenu from "@/components/EncodingMenu.svelte";
  import LeftPanel from "@/components/LeftPanel.svelte";
  import Notifications from "@/components/Notifications.svelte";
  import OutlinePanel from "@/components/OutlinePanel.svelte";
  import Rail from "@/components/Rail.svelte";
  import StatusBar from "@/components/StatusBar.svelte";
  import Toolbar from "@/components/Toolbar.svelte";
  import { focusEditor } from "@/lib/dom";
  import { clamp } from "@/lib/format";
  import { attachKeyboard } from "@/lib/keyboard";
  import { editor } from "@/state/editor.svelte";
  import { settings } from "@/state/settings.svelte";

  let leftWidth = $state(264);
  let rightWidth = $state(240);

  onMount(() => {
    const detach = attachKeyboard();
    void editor
      .boot()
      .then(() => settings.load(editor.stats?.path ?? undefined))
      .then(focusEditor);
    return detach;
  });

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

<div class="app" class:focus={editor.focusMode} data-mode={editor.mode}>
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
    <EditorSurface />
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
</div>
