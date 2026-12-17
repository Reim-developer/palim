<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { focusFindQuery } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import type { PanelId } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";

  function toggle(panel: PanelId, onOpen?: () => void): void {
    const opening = !(editor.leftOpen && editor.panel === panel);
    editor.togglePanel(panel);
    if (opening) onOpen?.();
  }
</script>

<!-- Single rail. Panels are cards, not permanent chrome. -->
<nav class="rail" aria-label="Panels">
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "files"}
    title="Files ({keyBindings.hintFor('panelFiles')})"
    onclick={() => toggle("files")}
  >
    <Icon name="files" /><span>Files</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "find"}
    title="Find ({keyBindings.hintFor('find')})"
    onclick={() => toggle("find", focusFindQuery)}
  >
    <Icon name="search" /><span>Find</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "layers"}
    title="Layers: journal and history ({keyBindings.hintFor('panelLayers')})"
    onclick={() => toggle("layers")}
  >
    <Icon name="layers" /><span>Layers</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.rightOpen}
    title="Outline ({keyBindings.hintFor('panelOutline')})"
    onclick={() => editor.toggleOutline()}
  >
    <Icon name="outline" /><span>Outline</span>
  </button>
  <div class="rail-spacer"></div>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "settings"}
    title="Settings ({keyBindings.hintFor('settings')})"
    onclick={() => toggle("settings")}
  >
    <Icon name="gear" /><span>Settings</span>
  </button>
</nav>
