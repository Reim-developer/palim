<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { onMount } from "svelte";
  import Icon from "@/components/Icon.svelte";
  import TerminalView from "@/components/TerminalView.svelte";
  import { TERMINAL_MIN_HEIGHT } from "@/lib/terminal";
  import { focusEditor } from "@/lib/dom";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* Bottom terminal panel: session tabs, new and close actions,
   * and one emulator view per session. Height is dragged from
   * the top edge or adjusted with the keyboard on the
   * separator; the panel is a card like every other surface. */

  let viewportHeight = $state(
    typeof window === "undefined" ? 900 : window.innerHeight,
  );
  const maxHeight = $derived(
    Math.max(TERMINAL_MIN_HEIGHT, Math.floor(viewportHeight * 0.8)),
  );

  onMount(() => {
    const onResize = (): void => {
      viewportHeight = window.innerHeight;
      terminal.reclampHeight();
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  });

  function startResize(event: PointerEvent): void {
    event.preventDefault();
    const target = event.currentTarget as HTMLElement;
    target.setPointerCapture(event.pointerId);
    const startY = event.clientY;
    const startHeight = terminal.height;
    const move = (moveEvent: PointerEvent): void => {
      terminal.setHeight(startHeight + (startY - moveEvent.clientY));
    };
    const up = (): void => {
      target.removeEventListener("pointermove", move);
      target.removeEventListener("pointerup", up);
      target.removeEventListener("pointercancel", up);
    };
    target.addEventListener("pointermove", move);
    target.addEventListener("pointerup", up);
    target.addEventListener("pointercancel", up);
  }

  function resizeKeys(event: KeyboardEvent): void {
    const step = event.shiftKey ? 50 : 10;
    switch (event.key) {
      case "ArrowUp":
        event.preventDefault();
        terminal.setHeight(terminal.height + step);
        break;
      case "ArrowDown":
        event.preventDefault();
        terminal.setHeight(terminal.height - step);
        break;
      case "PageUp":
        event.preventDefault();
        terminal.setHeight(terminal.height + 50);
        break;
      case "PageDown":
        event.preventDefault();
        terminal.setHeight(terminal.height - 50);
        break;
      case "Home":
        event.preventDefault();
        terminal.setHeight(TERMINAL_MIN_HEIGHT);
        break;
      case "End":
        event.preventDefault();
        terminal.setHeight(maxHeight);
        break;
      default:
        break;
    }
  }

  function closePanel(): void {
    terminal.open = false;
    focusEditor();
  }

  function statusText(status: string): string {
    return status === "running" ? "" : `, ${status}`;
  }

  /* Tab list keyboard support: arrows move between sessions,
   * Home and End jump, Delete closes. Activation is
   * automatic, as in the editor tab strip. */
  function tabKeys(event: KeyboardEvent, key: number): void {
    const index = terminal.tabs.findIndex((tab) => tab.key === key);
    if (index === -1) return;
    let nextIndex: number | null = null;
    switch (event.key) {
      case "ArrowRight":
        nextIndex = (index + 1) % terminal.tabs.length;
        break;
      case "ArrowLeft":
        nextIndex =
          (index - 1 + terminal.tabs.length) % terminal.tabs.length;
        break;
      case "Home":
        nextIndex = 0;
        break;
      case "End":
        nextIndex = terminal.tabs.length - 1;
        break;
      case "Delete":
        event.preventDefault();
        void terminal.closeTab(key);
        return;
      default:
        return;
    }
    event.preventDefault();
    const next = terminal.tabs[nextIndex];
    if (!next) return;
    terminal.select(next.key, false);
    document.getElementById(`palim-terminal-tab-${next.key}`)?.focus();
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
    <!-- Focusable separator: the ARIA window splitter pattern. -->
    <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
    <!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
    <div
      class="terminal-resizer"
      role="separator"
      aria-orientation="horizontal"
      aria-label="Resize terminal panel"
      aria-valuemin={TERMINAL_MIN_HEIGHT}
      aria-valuemax={maxHeight}
      aria-valuenow={terminal.height}
      tabindex="0"
      title="Drag to resize"
      onpointerdown={startResize}
      onkeydown={resizeKeys}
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
              id="palim-terminal-tab-{tab.key}"
              aria-selected={terminal.activeKey === tab.key}
              aria-controls="palim-terminal-panel-{tab.key}"
              aria-label="{tab.title}{statusText(tab.status)}"
              tabindex={terminal.activeKey === tab.key ? 0 : -1}
              class="terminal-tab-label"
              title={tab.title}
              onclick={() => terminal.select(tab.key)}
              onkeydown={(event) => tabKeys(event, tab.key)}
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
