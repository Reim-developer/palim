<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import TerminalView from "@/components/TerminalView.svelte";
  import { focusEditor } from "@/lib/dom";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* Bottom terminal panel: session tabs, new and close actions,
   * and one emulator view per session. Height is dragged from
   * the top edge; the panel is a card like every other surface. */

  function startResize(event: MouseEvent): void {
    event.preventDefault();
    const startY = event.clientY;
    const startHeight = terminal.height;
    const move = (moveEvent: MouseEvent): void => {
      terminal.setHeight(startHeight + (startY - moveEvent.clientY));
    };
    const up = (): void => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  }

  function closePanel(): void {
    terminal.open = false;
    focusEditor();
  }
</script>

<!-- Kept mounted while hidden so sessions keep their
     scrollback and keep receiving output. -->
  <section
    class="terminal-panel card"
    style="height: {terminal.height}px"
    aria-label="Terminal"
    hidden={!terminal.open}
  >
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div
      class="terminal-resizer"
      title="Drag to resize"
      onmousedown={startResize}
    ></div>
    <div class="terminal-head">
      <span class="terminal-title">Terminal</span>
      <div class="terminal-tabs" role="tablist" aria-label="Terminal sessions">
        {#each terminal.tabs as tab (tab.key)}
          <div
            class="terminal-tab"
            class:active={terminal.activeKey === tab.key}
          >
            <button
              type="button"
              role="tab"
              aria-selected={terminal.activeKey === tab.key}
              class="terminal-tab-label"
              title={tab.title}
              onclick={() => terminal.select(tab.key)}
            >
              {#if tab.status === "exited" || tab.status === "error"}
                <span class="terminal-tab-dot" aria-hidden="true"></span>
              {/if}
              {tab.title}
            </button>
            <button
              type="button"
              class="terminal-tab-close"
              title="Close terminal"
              aria-label="Close {tab.title}"
              onclick={() => void terminal.closeTab(tab.key)}
            >
              <Icon name="close" />
            </button>
          </div>
        {/each}
      </div>
      <div class="terminal-actions">
        {#if terminal.available}
          <button
            type="button"
            class="icon-btn small"
            title="New terminal ({keyBindings.hintFor('newTerminal')})"
            aria-label="New terminal"
            onclick={() => terminal.newTerminal()}
          >
            <Icon name="plus" />
          </button>
        {/if}
        <button
          type="button"
          class="icon-btn small"
          title="Close panel ({keyBindings.hintFor('toggleTerminal')})"
          aria-label="Close terminal panel"
          onclick={closePanel}
        >
          <Icon name="close" />
        </button>
      </div>
    </div>
    <div class="terminal-body">
      {#if !terminal.available}
        <div class="terminal-state">
          <p>Terminal is available in the desktop app.</p>
        </div>
      {:else if terminal.tabs.length === 0}
        <div class="terminal-state">
          <p>No terminal open.</p>
          <div class="terminal-state-actions">
            <button
              type="button"
              class="text-btn"
              onclick={() => terminal.newTerminal()}
            >
              New terminal
            </button>
          </div>
        </div>
      {:else}
        {#each terminal.tabs as tab (tab.key)}
          {#key tab.generation}
            <TerminalView {tab} active={terminal.activeKey === tab.key} />
          {/key}
        {/each}
      {/if}
    </div>
  </section>
