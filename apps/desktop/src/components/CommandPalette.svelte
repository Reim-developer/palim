<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import SymbolIcon from "@/components/SymbolIcon.svelte";
  import {
    focusEditor,
    focusFilterQuery,
    focusFindQuery,
    focusSearchQuery,
  } from "@/lib/dom";
  import { fuzzyRank, type OutlineKind } from "@/lib/format";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { settings } from "@/state/settings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* Command palette: runnable actions, open files, and
   * headings. Commands that cannot run now are not listed. */

  interface PaletteItem {
    kind: string;
    symbolKind?: OutlineKind;
    label: string;
    hint: string;
    /** False when the action focuses a panel input itself. */
    refocusEditor: boolean;
    run: () => void | Promise<void>;
  }

  let query = $state("");
  let index = $state(0);
  let inputEl: HTMLInputElement | undefined = $state(undefined);
  let listEl: HTMLDivElement | undefined = $state(undefined);

  function actions(): PaletteItem[] {
    const hint = keyBindings.hintFor.bind(keyBindings);
    const stats = editor.stats;
    const items: PaletteItem[] = [
      {
        kind: "command",
        label: "New file",
        hint: hint("newFile"),
        refocusEditor: true,
        run: () => editor.newDocument(),
      },
      {
        kind: "command",
        label: "Open file",
        hint: hint("openFile"),
        refocusEditor: true,
        run: () => editor.openFile(),
      },
      {
        kind: "command",
        label: "Open directory",
        hint: hint("openDirectory"),
        refocusEditor: true,
        run: () => editor.openDirectory(),
      },
      {
        kind: "command",
        label: "Save",
        hint: hint("save"),
        refocusEditor: true,
        run: () => editor.save(),
      },
      {
        kind: "command",
        label: "Save as",
        hint: hint("saveAs"),
        refocusEditor: true,
        run: () => editor.saveAs(),
      },
      {
        kind: "command",
        label: "Close tab",
        hint: hint("closeTab"),
        refocusEditor: true,
        run: () => editor.closeActiveTab(),
      },
      {
        kind: "command",
        label: "Undo",
        hint: hint("undo"),
        refocusEditor: true,
        run: () => editor.undo(),
      },
      {
        kind: "command",
        label: "Redo",
        hint: hint("redo"),
        refocusEditor: true,
        run: () => editor.redo(),
      },
      {
        kind: "command",
        label: "Find in file",
        hint: hint("find"),
        refocusEditor: false,
        run: async () => {
          await editor.openFind();
          focusFindQuery();
        },
      },
      {
        kind: "command",
        label: "Replace…",
        hint: hint("replace"),
        refocusEditor: false,
        run: async () => {
          await editor.openFind({ replace: true });
          focusFindQuery();
        },
      },
      {
        kind: "command",
        label: "Search in folder",
        hint: hint("searchFolder"),
        refocusEditor: false,
        run: async () => {
          await editor.openSearch();
          focusSearchQuery();
        },
      },
      {
        kind: "command",
        label: "Change encoding (reopen or convert)",
        hint: "",
        refocusEditor: true,
        run: () => {
          editor.encodingMenu = "encoding";
        },
      },
      {
        kind: "command",
        label: "Change line ending",
        hint: "",
        refocusEditor: true,
        run: () => {
          editor.encodingMenu = "eol";
        },
      },
      {
        kind: "command",
        label: "Toggle Files panel",
        hint: hint("panelFiles"),
        refocusEditor: true,
        run: () => editor.togglePanel("files"),
      },
      {
        kind: "command",
        label: "Toggle Git panel",
        hint: hint("panelGit"),
        refocusEditor: true,
        run: () => editor.togglePanel("git"),
      },
      {
        kind: "command",
        label: "Toggle Layers panel",
        hint: hint("panelLayers"),
        refocusEditor: true,
        run: () => editor.togglePanel("layers"),
      },
      {
        kind: "command",
        label: "Toggle Outline",
        hint: hint("panelOutline"),
        refocusEditor: true,
        run: () => editor.toggleOutline(),
      },
      {
        kind: "command",
        label: "Open Settings",
        hint: hint("settings"),
        refocusEditor: false,
        run: () => editor.showPanel("settings"),
      },
      {
        kind: "command",
        label: "Open User Settings (JSON)",
        hint: settings.stateFor("user").path,
        refocusEditor: true,
        run: () => settings.openSettings("user"),
      },
      {
        kind: "command",
        label: "Open Workspace Settings (JSON)",
        hint: settings.stateFor("workspace").path,
        refocusEditor: true,
        run: () => settings.openSettings("workspace"),
      },
      {
        kind: "command",
        label: "Filter lines",
        hint: hint("filterLines"),
        refocusEditor: false,
        run: async () => {
          await editor.openFilter();
          focusFilterQuery();
        },
      },
      {
        kind: "command",
        label: "Go to definition",
        hint: hint("goToDefinition"),
        refocusEditor: true,
        run: () => editor.goToDefinition(),
      },
      {
        kind: "command",
        label: "Hover",
        hint: hint("hover"),
        refocusEditor: true,
        run: () => editor.showHover(),
      },
      {
        kind: "command",
        label: "Completion",
        hint: hint("completion"),
        refocusEditor: true,
        run: () => editor.triggerCompletion(),
      },
      {
        kind: "command",
        label: "Rename symbol",
        hint: hint("renameSymbol"),
        refocusEditor: false,
        run: () => editor.lsp.renameSymbol(),
      },
      {
        kind: "command",
        label: "Find references",
        hint: hint("findReferences"),
        refocusEditor: true,
        run: () => editor.lsp.findReferences(),
      },
      {
        kind: "command",
        label: "Code actions",
        hint: hint("codeActions"),
        refocusEditor: true,
        run: () => editor.lsp.showCodeActions(),
      },
      {
        kind: "command",
        label: "Signature help",
        hint: hint("signatureHelp"),
        refocusEditor: true,
        run: () => editor.lsp.showSignatureHelp(),
      },
      {
        kind: "command",
        label: "Follow tail",
        hint: hint("followTail"),
        refocusEditor: true,
        run: () => editor.toggleFollowTail(),
      },
      {
        kind: "command",
        label: "Split editor right",
        hint: hint("splitRight"),
        refocusEditor: true,
        run: () => editor.splitEditor("row"),
      },
      {
        kind: "command",
        label: "Split editor down",
        hint: hint("splitDown"),
        refocusEditor: true,
        run: () => editor.splitEditor("column"),
      },
      {
        kind: "command",
        label: "Open to side",
        hint: hint("openToSide"),
        refocusEditor: true,
        run: () => editor.openActiveToSide(),
      },
      {
        kind: "command",
        label: "Focus next editor group",
        hint: hint("focusNextGroup"),
        refocusEditor: true,
        run: () => editor.focusNeighborGroup(1),
      },
      {
        kind: "command",
        label: "Focus previous editor group",
        hint: hint("focusPreviousGroup"),
        refocusEditor: true,
        run: () => editor.focusNeighborGroup(-1),
      },
      {
        kind: "command",
        label: "Close editor group",
        hint: hint("closeGroup"),
        refocusEditor: true,
        run: () => editor.closeGroup(),
      },
      {
        kind: "command",
        label: "Toggle terminal",
        hint: hint("toggleTerminal"),
        refocusEditor: false,
        run: () => terminal.toggle(),
      },
      {
        kind: "command",
        label: "New terminal",
        hint: hint("newTerminal"),
        refocusEditor: false,
        run: () => terminal.newTerminal(),
      },
      {
        kind: "command",
        label: "Close terminal",
        hint: "",
        refocusEditor: false,
        run: async () => {
          if (terminal.activeKey !== null) {
            await terminal.closeTab(terminal.activeKey);
          }
        },
      },
      {
        kind: "command",
        label: "Toggle Focus mode",
        hint: hint("focusMode"),
        refocusEditor: true,
        run: () => editor.toggleFocusMode(),
      },
      {
        kind: "command",
        label:
          editor.mode === "insert"
            ? "Enter Normal mode"
            : "Enter Insert mode",
        hint: `${hint("normalMode")} / ${hint("insertMode")}`,
        refocusEditor: true,
        run: () =>
          editor.setMode(editor.mode === "insert" ? "normal" : "insert"),
      },
      {
        kind: "command",
        label: "Go to top",
        hint: hint("goTop"),
        refocusEditor: true,
        run: () => editor.goTo(0, 0),
      },
      {
        kind: "command",
        label: "Go to bottom",
        hint: hint("goBottom"),
        refocusEditor: true,
        run: () =>
          editor.stats
            ? editor.goTo(editor.stats.lines - 1, 0)
            : undefined,
      },
    ];
    const unavailable = new Set<string>();
    if (!stats) {
      for (const label of [
        "Save",
        "Save as",
        "Close tab",
        "Undo",
        "Redo",
        "Find in file",
        "Replace…",
        "Change encoding (reopen or convert)",
        "Change line ending",
        "Go to top",
        "Go to bottom",
        "Filter lines",
        "Follow tail",
        "Go to definition",
        "Hover",
        "Completion",
        "Rename symbol",
        "Find references",
        "Code actions",
        "Signature help",
        "Enter Normal mode",
        "Enter Insert mode",
        "Open to side",
      ]) {
        unavailable.add(label);
      }
    } else if (editor.isImage) {
      for (const label of [
        "Save",
        "Save as",
        "Undo",
        "Redo",
        "Find in file",
        "Replace…",
        "Change encoding (reopen or convert)",
        "Change line ending",
        "Go to top",
        "Go to bottom",
        "Filter lines",
        "Follow tail",
        "Go to definition",
        "Hover",
        "Completion",
        "Rename symbol",
        "Find references",
        "Code actions",
        "Signature help",
        "Enter Normal mode",
        "Enter Insert mode",
      ]) {
        unavailable.add(label);
      }
    } else {
      if (!editor.lspStatus) {
        unavailable.add("Go to definition");
        unavailable.add("Hover");
        unavailable.add("Completion");
        unavailable.add("Rename symbol");
        unavailable.add("Find references");
        unavailable.add("Code actions");
        unavailable.add("Signature help");
      }
      if (stats.undoDepth === 0) unavailable.add("Undo");
      if (stats.redoDepth === 0) unavailable.add("Redo");
    }
    if (!terminal.available) {
      unavailable.add("New terminal");
      unavailable.add("Close terminal");
    } else if (terminal.tabs.length === 0) {
      unavailable.add("Close terminal");
    }
    if (editor.groups.length < 2) {
      unavailable.add("Focus next editor group");
      unavailable.add("Focus previous editor group");
      unavailable.add("Close editor group");
    }
    const runnable = items.filter((item) => !unavailable.has(item.label));
    items.length = 0;
    items.push(...runnable);
    for (const doc of editor.docs) {
      items.push({
        kind: "file",
        label: doc.name,
        hint: doc.path ?? "untitled",
        refocusEditor: true,
        run: () => editor.activateTab(doc.id),
      });
    }
    for (const entry of editor.outline) {
      items.push({
        kind: entry.kind,
        symbolKind: entry.kind,
        label: entry.label,
        hint: `line ${entry.line + 1}`,
        refocusEditor: true,
        run: () => editor.goTo(entry.line, 0),
      });
    }
    return items;
  }

  const items = $derived(
    fuzzyRank(query, actions(), (item) => item.label),
  );

  $effect(() => {
    if (editor.paletteOpen) {
      query = "";
      index = 0;
      inputEl?.focus();
      void editor.refreshOutline();
    }
  });

  $effect(() => {
    listEl?.children[index]?.scrollIntoView({ block: "nearest" });
  });

  async function runItem(at: number): Promise<void> {
    const item = items[at];
    editor.paletteOpen = false;
    if (item) await item.run();
    if (!item || item.refocusEditor) focusEditor();
  }

  function onKeyDown(event: KeyboardEvent): void {
    if (event.key === "ArrowDown") {
      event.preventDefault();
      index = Math.min(items.length - 1, index + 1);
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      index = Math.max(0, index - 1);
    } else if (event.key === "Enter") {
      event.preventDefault();
      void runItem(index);
    } else if (event.key === "Escape") {
      event.preventDefault();
      editor.paletteOpen = false;
      focusEditor();
    }
  }
</script>

{#if editor.paletteOpen}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="palette"
    onmousedown={(event) => {
      if (event.target === event.currentTarget) editor.paletteOpen = false;
    }}
  >
    <div class="palette-card" role="dialog" aria-label="Command palette">
      <input
        class="palette-input"
        type="text"
        placeholder="Type a command, open file, or heading"
        spellcheck="false"
        aria-label="Command palette"
        bind:this={inputEl}
        bind:value={query}
        oninput={() => (index = 0)}
        onkeydown={onKeyDown}
      />
      <div class="palette-list" bind:this={listEl}>
        {#if items.length === 0}
          <div class="palette-empty">
            No matching command, open file, or heading.
          </div>
        {:else}
          {#each items as item, at}
            <button
              type="button"
              class="palette-row"
              class:selected={at === index}
              onclick={() => void runItem(at)}
              onmouseenter={() => (index = at)}
            >
              <span class="kind">
                {#if item.symbolKind}
                  <SymbolIcon kind={item.symbolKind} />
                {/if}
                <span>{item.kind}</span>
              </span>
              <span class="label">{item.label}</span>
              <span class="hint" title={item.hint}>{item.hint}</span>
            </button>
          {/each}
        {/if}
      </div>
      <div class="palette-foot">
        {#if editor.stats && editor.stats.lines > 1000}
          <span>Headings from first 1,000 lines</span>
        {/if}
        <span><kbd>↑↓</kbd> navigate</span>
        <span><kbd>Enter</kbd> run</span>
        <span><kbd>Esc</kbd> close</span>
      </div>
    </div>
  </div>
{/if}
