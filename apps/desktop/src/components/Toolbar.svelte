<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
</script>

<!-- Command bar: one entry point for every action. -->
<header class="toolbar">
  <div class="brand">
    <Icon name="logo" />
    <span class="brand-word">Palim</span>
  </div>
  <button
    class="palette-open"
    title="Command palette ({keyBindings.hintFor('palette')})"
    onclick={() => (editor.paletteOpen = true)}
  >
    <Icon name="search" />
    <span class="palette-hint">Search, open, or run a command</span>
    <kbd>{keyBindings.hintFor("palette")}</kbd>
  </button>
  <div class="toolbar-spacer"></div>
  <button
    class="icon-btn"
    title="Focus mode ({keyBindings.hintFor('focusMode')})"
    aria-label="Focus mode"
    onclick={() => {
      editor.toggleFocusMode();
      focusEditor();
    }}
  >
    <Icon name="focus" />
  </button>
</header>
