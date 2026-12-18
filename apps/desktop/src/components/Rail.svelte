<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { focusSearchQuery } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import type { PanelId } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { terminal } from "@/state/terminal.svelte";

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
    class:active={editor.leftOpen && editor.panel === "search"}
    title="Search ({keyBindings.hintFor('searchFolder')})"
    onclick={() => {
      if (editor.leftOpen && editor.panel === "search") {
        editor.togglePanel("search");
      } else {
        void editor.openSearch().then(focusSearchQuery);
      }
    }}
  >
    <Icon name="search" /><span>Search</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "git"}
    title="Git ({keyBindings.hintFor('panelGit')})"
    onclick={() => toggle("git")}
  >
    <Icon name="git" /><span>Git</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "layers"}
    title="Layers: undo and redo ({keyBindings.hintFor('panelLayers')})"
    onclick={() => toggle("layers")}
  >
    <Icon name="layers" /><span>Layers</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "database"}
    title="Database"
    onclick={() => toggle("database")}
  >
    <Icon name="database" /><span>Database</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "review"}
    title="Review: merge and agent transactions"
    onclick={() => toggle("review")}
  >
    <Icon name="merge" /><span>Review</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.leftOpen && editor.panel === "plugins"}
    title="Plugins"
    onclick={() => toggle("plugins")}
  >
    <Icon name="plugin" /><span>Plugins</span>
  </button>
  <button
    class="rail-btn"
    class:active={editor.rightOpen}
    title="Outline ({keyBindings.hintFor('panelOutline')})"
    onclick={() => editor.toggleOutline()}
  >
    <Icon name="outline" /><span>Outline</span>
  </button>
  <button
    class="rail-btn"
    class:active={terminal.open}
    title="Terminal ({keyBindings.hintFor('toggleTerminal')})"
    onclick={() => terminal.toggle()}
  >
    <Icon name="terminal" /><span>Terminal</span>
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
