<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import MenuBar from "@/components/MenuBar.svelte";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
</script>

<!-- Menu bar and command palette: menus discover commands, the
     palette runs them fast. -->
<header class="toolbar">
  <div class="brand">
    <Icon name="logo" />
    <span class="brand-word">Palim</span>
  </div>
  <MenuBar />
  <button
    class="palette-open"
    onclick={() => (editor.paletteOpen = true)}
  >
    <Icon name="search" />
    <span class="palette-hint">Run a command or switch tab</span>
    <kbd>{keyBindings.hintFor("palette")}</kbd>
  </button>
</header>
