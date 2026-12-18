<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { onMount } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import { WebLinksAddon } from "@xterm/addon-web-links";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import "@xterm/xterm/css/xterm.css";
  import { TERMINAL_THEME, exitMessage } from "@/lib/terminal";
  import type { TerminalTab } from "@/lib/terminal";
  import { settings } from "@/state/settings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* One terminal session: an xterm.js emulator over a real
   * shell. The emulator owns rendering, selection, scrollback,
   * and link detection; this component owns fitting it to the
   * panel and forwarding input, output, and resizes. */

  let { tab, active }: { tab: TerminalTab; active: boolean } = $props();

  let hostEl: HTMLDivElement | undefined = $state(undefined);
  let emulator: Terminal | null = null;
  let fitAddon: FitAddon | null = null;
  let fitQueued = false;

  function fit(): void {
    if (!emulator || !fitAddon || !hostEl || hostEl.clientWidth === 0) return;
    try {
      fitAddon.fit();
    } catch {
      /* A panel measured mid-layout can report a zero size. */
    }
  }

  function queueFit(focus = false): void {
    if (fitQueued) return;
    fitQueued = true;
    requestAnimationFrame(() => {
      fitQueued = false;
      fit();
      if (focus) emulator?.focus();
    });
  }

  onMount(() => {
    if (!hostEl) return;
    const term = new Terminal({
      fontFamily:
        '"JetBrains Mono", ui-monospace, "Cascadia Mono", Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: settings.effective.terminal.scrollback,
      theme: { ...TERMINAL_THEME },
    });
    emulator = term;
    fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    term.loadAddon(
      new WebLinksAddon((_event, uri) => {
        void openUrl(uri).catch(() => undefined);
      }),
    );

    /* Copy and paste follow terminal convention: Ctrl+C stays
     * with the shell as interrupt, Ctrl+Shift+C copies the
     * selection, Ctrl+Shift+V pastes. Everything else belongs
     * to the shell. */
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") return true;
      const key = event.key.toLowerCase();
      if (event.ctrlKey && event.shiftKey && key === "c") {
        if (term.hasSelection()) {
          void navigator.clipboard
            .writeText(term.getSelection())
            .catch(() => undefined);
          return false;
        }
        return true;
      }
      if (event.ctrlKey && event.shiftKey && key === "v") {
        void navigator.clipboard
          .readText()
          .then((text) => {
            if (text) term.paste(text);
          })
          .catch(() => undefined);
        return false;
      }
      return true;
    });

    const dataDisposable = term.onData((data) => {
      void terminal.write(tab.key, data);
    });
    const resizeDisposable = term.onResize(({ cols, rows }) => {
      void terminal.resize(tab.key, cols, rows);
    });
    const unregister = terminal.registerHandler(tab.key, (data) => {
      term.write(data);
    });

    term.open(hostEl);
    fit();
    void terminal.start(tab.key, term.cols, term.rows);
    if (active) queueFit(true);

    const observer = new ResizeObserver(() => queueFit());
    observer.observe(hostEl);

    return () => {
      observer.disconnect();
      dataDisposable.dispose();
      resizeDisposable.dispose();
      unregister();
      term.dispose();
      emulator = null;
      fitAddon = null;
    };
  });

  /* Becoming the active tab, reopening the panel, or an
   * explicit focus request refits and focuses. Inactive views
   * stay mounted so scrollback and shell state survive. */
  $effect(() => {
    void terminal.focusNonce;
    if (active && terminal.open) queueFit(true);
  });

  $effect(() => {
    if (emulator) {
      emulator.options.scrollback = settings.effective.terminal.scrollback;
    }
  });
</script>

<div class="terminal-view" hidden={!active}>
  <div class="terminal-host" bind:this={hostEl}></div>
  {#if tab.status === "error"}
    <div class="terminal-state">
      <p>{tab.error}</p>
      <div class="terminal-state-actions">
        <button
          type="button"
          class="text-btn"
          onclick={() => void terminal.restart(tab.key)}
        >
          Try again
        </button>
        <button
          type="button"
          class="text-btn terminal-quiet-btn"
          onclick={() => void terminal.closeTab(tab.key)}
        >
          Close
        </button>
      </div>
    </div>
  {:else if tab.status === "exited"}
    <div class="terminal-exit">
      <span>{exitMessage(tab)}</span>
      <button
        type="button"
        class="terminal-exit-btn"
        onclick={() => void terminal.restart(tab.key)}
      >
        Restart
      </button>
      <button
        type="button"
        class="terminal-exit-btn"
        onclick={() => void terminal.closeTab(tab.key)}
      >
        Close
      </button>
    </div>
  {/if}
</div>
