<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { onMount, untrack } from "svelte";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import { WebLinksAddon } from "@xterm/addon-web-links";
  import { openUrl } from "@tauri-apps/plugin-opener";
  import { eventToKeys } from "@palim/keybindings";
  import "@xterm/xterm/css/xterm.css";
  import {
    TERMINAL_THEME,
    aggregateScrollback,
    exitMessage,
    isAllowedTerminalLink,
    terminalKeyDecision,
  } from "@/lib/terminal";
  import type { TerminalTab } from "@/lib/terminal";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { settings } from "@/state/settings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* One terminal session: an xterm.js emulator over a real
   * shell. The emulator owns rendering, selection, scrollback,
   * and link detection; this component owns fitting it to the
   * panel and forwarding input, output, and resizes. Output is
   * acknowledged only after the emulator processes it, which
   * is what bounds every queue between shell and screen. */

  let { tab, active }: { tab: TerminalTab; active: boolean } = $props();
  /* One view instance serves one generation; restart remounts. */
  const generation = untrack(() => tab.generation);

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

  /* Terminal output is untrusted: only allowlisted schemes
   * open, and a blocked or failed link says so plainly. */
  function openLink(uri: string): void {
    if (!isAllowedTerminalLink(uri)) {
      editor.notify(
        "Link blocked: only http, https, and mailto links can be opened",
      );
      return;
    }
    void openUrl(uri).catch(() => editor.notify("Could not open link"));
  }

  onMount(() => {
    if (!hostEl) return;
    const term = new Terminal({
      fontFamily:
        '"JetBrains Mono", ui-monospace, "Cascadia Mono", Consolas, monospace',
      fontSize: 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: aggregateScrollback(
        settings.effective.terminal.scrollback,
        terminal.tabs.length,
      ),
      theme: { ...TERMINAL_THEME },
      linkHandler: {
        allowNonHttpProtocols: true,
        activate: (_event, uri) => openLink(uri),
      },
    });
    emulator = term;
    fitAddon = new FitAddon();
    term.loadAddon(fitAddon);
    term.loadAddon(
      new WebLinksAddon((_event, uri) => {
        openLink(uri);
      }),
    );

    /* Copy and paste follow terminal convention: Ctrl+C stays
     * with the shell as interrupt, Ctrl+Shift+C copies the
     * selection (and does nothing without one), Ctrl+Shift+V
     * pastes. The toggle and new-terminal commands, however
     * they are rebound, never reach the shell. Everything else
     * belongs to the shell. */
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown") return true;
      const chord = eventToKeys(event);
      if (
        chord &&
        terminalKeyDecision(keyBindings.bindings, chord, "").action !== "pass"
      ) {
        return false;
      }
      const key = event.key.toLowerCase();
      if (event.ctrlKey && event.shiftKey && key === "c") {
        if (term.hasSelection()) {
          void navigator.clipboard
            .writeText(term.getSelection())
            .catch(() => editor.notify("Could not copy to the clipboard"));
        }
        return false;
      }
      if (event.ctrlKey && event.shiftKey && key === "v") {
        void navigator.clipboard
          .readText()
          .then((text) => {
            if (text) term.paste(text);
          })
          .catch(() => editor.notify("Could not paste from the clipboard"));
        return false;
      }
      return true;
    });

    const dataDisposable = term.onData((data) => {
      terminal.write(tab.key, generation, data);
    });
    const resizeDisposable = term.onResize(({ cols, rows }) => {
      terminal.resize(tab.key, generation, cols, rows);
    });
    let disposed = false;
    const unregister = terminal.registerHandler(
      tab.key,
      generation,
      (data, done) => {
        if (disposed) {
          done();
          return;
        }
        try {
          term.write(data, done);
        } catch {
          done();
          editor.notify("Terminal output could not be displayed");
        }
      },
    );

    term.open(hostEl);
    fit();
    void terminal
      .start(tab.key, generation, term.cols, term.rows)
      .then(() => queueFit(active));
    if (active) queueFit(true);

    const observer = new ResizeObserver(() => queueFit());
    observer.observe(hostEl);

    return () => {
      disposed = true;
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

  /* The configured scrollback, within the aggregate bound
   * across sessions. */
  $effect(() => {
    if (emulator) {
      emulator.options.scrollback = aggregateScrollback(
        settings.effective.terminal.scrollback,
        terminal.tabs.length,
      );
    }
  });
</script>

<div
  class="terminal-view"
  role="tabpanel"
  id="palim-terminal-panel-{tab.key}"
  aria-labelledby="palim-terminal-tab-{tab.key}"
  hidden={!active}
>
  <div class="terminal-host" bind:this={hostEl}></div>
  {#if tab.status === "error"}
    <div class="terminal-state" role="status">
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
    <div class="terminal-exit" role="status">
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
