<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import {
    focusEditor,
    focusFilterQuery,
    focusFindQuery,
    focusSearchQuery,
  } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { settings } from "@/state/settings.svelte";
  import { terminal } from "@/state/terminal.svelte";

  /* Menu bar: File, Edit, and View. The command palette stays
   * the fast path; menus are where commands are discovered, so
   * every item is a real command with its current binding as the
   * hint, and state (panel open, focus mode) is a check mark,
   * never repeated as text. */

  interface MenuItem {
    label: string;
    hint: string;
    checked?: boolean;
    disabled?: boolean;
    /** False when the action focuses a panel input itself. */
    refocusEditor: boolean;
    run: () => void | Promise<void>;
  }

  interface Menu {
    id: string;
    label: string;
    items: (MenuItem | "separator")[];
  }

  let openId = $state<string | null>(null);

  $effect(() => {
    editor.menuOpen = openId !== null;
  });
  let barEl: HTMLDivElement | undefined = $state(undefined);

  function menus(): Menu[] {
    const hint = keyBindings.hintFor.bind(keyBindings);
    const hasDocument = editor.stats !== null;
    const hasTextDocument = hasDocument && !editor.isImage;
    return [
      {
        id: "file",
        label: "File",
        items: [
          {
            label: "New File",
            hint: hint("newFile"),
            refocusEditor: true,
            run: () => editor.newDocument(),
          },
          {
            label: "Open File",
            hint: hint("openFile"),
            refocusEditor: true,
            run: () => editor.openFile(),
          },
          {
            label: "Open Directory",
            hint: hint("openDirectory"),
            refocusEditor: true,
            run: () => editor.openDirectory(),
          },
          "separator",
          {
            label: "Save",
            hint: hint("save"),
            disabled: !hasTextDocument,
            refocusEditor: true,
            run: () => editor.save(),
          },
          {
            label: "Save As",
            hint: hint("saveAs"),
            disabled: !hasTextDocument,
            refocusEditor: true,
            run: () => editor.saveAs(),
          },
          {
            label: "Close Tab",
            hint: hint("closeTab"),
            disabled: !hasDocument,
            refocusEditor: true,
            run: () => editor.closeActiveTab(),
          },
          "separator",
          {
            label: "Open User Settings (JSON)",
            hint: "",
            refocusEditor: true,
            run: () => settings.openSettings("user"),
          },
          {
            label: "Open Workspace Settings (JSON)",
            hint: "",
            refocusEditor: true,
            run: () => settings.openSettings("workspace"),
          },
        ],
      },
      {
        id: "edit",
        label: "Edit",
        items: [
          {
            label: "Undo",
            hint: hint("undo"),
            disabled: !editor.stats || editor.stats.undoDepth === 0,
            refocusEditor: true,
            run: () => editor.undo(),
          },
          {
            label: "Redo",
            hint: hint("redo"),
            disabled: !editor.stats || editor.stats.redoDepth === 0,
            refocusEditor: true,
            run: () => editor.redo(),
          },
          "separator",
          {
            label: "Cut",
            hint: hint("cut"),
            disabled: !editor.selection,
            refocusEditor: true,
            run: () => editor.cutSelection(),
          },
          {
            label: "Copy",
            hint: hint("copy"),
            disabled: !editor.selection,
            refocusEditor: true,
            run: () => editor.copySelection(),
          },
          {
            label: "Paste",
            hint: hint("paste"),
            disabled: !hasTextDocument,
            refocusEditor: true,
            run: () => editor.paste(),
          },
          {
            label: "Select All",
            hint: hint("selectAll"),
            disabled: !hasTextDocument,
            refocusEditor: true,
            run: () => editor.selectAll(),
          },
          "separator",
          {
            label: "Find",
            hint: hint("find"),
            disabled: !hasTextDocument,
            refocusEditor: false,
            run: async () => {
              await editor.openFind();
              focusFindQuery();
            },
          },
          {
            label: "Replace…",
            hint: hint("replace"),
            disabled: !hasTextDocument,
            refocusEditor: false,
            run: async () => {
              await editor.openFind({ replace: true });
              focusFindQuery();
            },
          },
        ],
      },
      {
        id: "view",
        label: "View",
        items: [
          {
            label: "Files",
            hint: hint("panelFiles"),
            checked: editor.leftOpen && editor.panel === "files",
            refocusEditor: true,
            run: () => editor.togglePanel("files"),
          },
          {
            label: "Search",
            hint: hint("searchFolder"),
            checked: editor.leftOpen && editor.panel === "search",
            refocusEditor: false,
            run: async () => {
              await editor.openSearch();
              focusSearchQuery();
            },
          },
          {
            label: "Layers",
            hint: hint("panelLayers"),
            checked: editor.leftOpen && editor.panel === "layers",
            refocusEditor: true,
            run: () => editor.togglePanel("layers"),
          },
          {
            label: "Outline",
            hint: hint("panelOutline"),
            checked: editor.rightOpen,
            refocusEditor: true,
            run: () => editor.toggleOutline(),
          },
          {
            label: "Terminal",
            hint: hint("toggleTerminal"),
            checked: terminal.open,
            refocusEditor: false,
            run: () => terminal.toggle(),
          },
          {
            label: "New Terminal",
            hint: hint("newTerminal"),
            disabled: !terminal.available,
            refocusEditor: false,
            run: () => { terminal.newTerminal(); },
          },
          "separator",
          {
            label: "Command Palette",
            hint: hint("palette"),
            refocusEditor: false,
            run: () => {
              editor.paletteOpen = true;
            },
          },
          {
            label: "Filter Lines…",
            hint: hint("filterLines"),
            checked: editor.filterOpen,
            disabled: !hasTextDocument,
            refocusEditor: false,
            run: async () => {
              await editor.openFilter();
              focusFilterQuery();
            },
          },
          {
            label: "Follow Tail",
            hint: hint("followTail"),
            checked: editor.followTail,
            disabled:
              !hasTextDocument ||
              editor.backendKind !== "tauri" ||
              editor.stats?.path === null ||
              editor.stats?.dirty === true,
            refocusEditor: true,
            run: () => editor.toggleFollowTail(),
          },
          "separator",
          {
            label: "Split Editor Right",
            hint: hint("splitRight"),
            refocusEditor: true,
            run: () => editor.splitEditor("row"),
          },
          {
            label: "Split Editor Down",
            hint: hint("splitDown"),
            refocusEditor: true,
            run: () => editor.splitEditor("column"),
          },
          {
            label: "Open to Side",
            hint: hint("openToSide"),
            disabled: !hasDocument,
            refocusEditor: true,
            run: () => editor.openActiveToSide(),
          },
          {
            label: "Focus Next Editor Group",
            hint: hint("focusNextGroup"),
            disabled: editor.groups.length < 2,
            refocusEditor: true,
            run: () => editor.focusNeighborGroup(1),
          },
          {
            label: "Focus Previous Editor Group",
            hint: hint("focusPreviousGroup"),
            disabled: editor.groups.length < 2,
            refocusEditor: true,
            run: () => editor.focusNeighborGroup(-1),
          },
          {
            label: "Close Editor Group",
            hint: hint("closeGroup"),
            disabled: editor.groups.length < 2,
            refocusEditor: true,
            run: () => editor.closeGroup(),
          },
          {
            label: "Focus Mode",
            hint: hint("focusMode"),
            checked: editor.focusMode,
            refocusEditor: true,
            run: () => editor.toggleFocusMode(),
          },
        ],
      },
    ];
  }

  function menuButtons(): HTMLButtonElement[] {
    return barEl
      ? [...barEl.querySelectorAll<HTMLButtonElement>("[data-menu-button]")]
      : [];
  }

  function menuItems(): HTMLButtonElement[] {
    return barEl
      ? [
          ...barEl.querySelectorAll<HTMLButtonElement>(
            "[data-menu-item]:not(:disabled)",
          ),
        ]
      : [];
  }

  function close(refocus: boolean): void {
    const wasOpen = openId;
    openId = null;
    if (refocus && wasOpen) {
      menuButtons()
        .find((button) => button.dataset.menuButton === wasOpen)
        ?.focus();
    }
  }

  async function runItem(item: MenuItem): Promise<void> {
    openId = null;
    await item.run();
    if (item.refocusEditor) focusEditor();
  }

  function onButtonKeyDown(event: KeyboardEvent, menu: Menu): void {
    if (event.key === "ArrowDown" || event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      openId = menu.id;
      window.setTimeout(() => menuItems()[0]?.focus(), 0);
    } else if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
      event.preventDefault();
      const buttons = menuButtons();
      const at = buttons.findIndex(
        (button) => button.dataset.menuButton === menu.id,
      );
      const next =
        buttons[
          (at + (event.key === "ArrowRight" ? 1 : -1) + buttons.length) %
            buttons.length
        ];
      next?.focus();
      if (openId) openId = next?.dataset.menuButton ?? null;
    } else if (event.key === "Escape" && openId) {
      event.preventDefault();
      close(true);
    }
  }

  function onMenuKeyDown(event: KeyboardEvent, menu: Menu): void {
    const items = menuItems();
    const at = items.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "ArrowDown") {
      event.preventDefault();
      items[(at + 1) % items.length]?.focus();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      items[(at - 1 + items.length) % items.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      items[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      items[items.length - 1]?.focus();
    } else if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
      event.preventDefault();
      const all = menus();
      const index = all.findIndex((entry) => entry.id === menu.id);
      const next =
        all[
          (index + (event.key === "ArrowRight" ? 1 : -1) + all.length) %
            all.length
        ];
      if (next) {
        openId = next.id;
        window.setTimeout(() => menuItems()[0]?.focus(), 0);
      }
    } else if (event.key === "Escape") {
      event.preventDefault();
      close(true);
    } else if (event.key === "Tab") {
      close(false);
    }
  }
</script>

<svelte:window
  onmousedown={(event) => {
    if (openId && barEl && !barEl.contains(event.target as Node)) {
      openId = null;
    }
  }}
/>

<div class="menu-bar" bind:this={barEl}>
  {#each menus() as menu (menu.id)}
    <div class="menu">
      <button
        type="button"
        class="menu-button"
        class:open={openId === menu.id}
        data-menu-button={menu.id}
        aria-haspopup="menu"
        aria-expanded={openId === menu.id}
        onclick={() => (openId = openId === menu.id ? null : menu.id)}
        onmouseenter={() => {
          if (openId && openId !== menu.id) openId = menu.id;
        }}
        onkeydown={(event) => onButtonKeyDown(event, menu)}
      >
        {menu.label}
      </button>
      {#if openId === menu.id}
        <div
          class="menu-dropdown"
          role="menu"
          aria-label={menu.label}
          tabindex="-1"
          onkeydown={(event) => onMenuKeyDown(event, menu)}
        >
          {#each menu.items as item, at (at)}
            {#if item === "separator"}
              <div class="menu-separator" role="separator"></div>
            {:else}
              <button
                type="button"
                class="menu-item"
                role={item.checked === undefined
                  ? "menuitem"
                  : "menuitemcheckbox"}
                aria-checked={item.checked}
                data-menu-item
                disabled={item.disabled}
                onclick={() => void runItem(item)}
              >
                <span class="menu-check">{item.checked ? "✓" : ""}</span>
                <span class="menu-label">{item.label}</span>
                {#if item.hint}<span class="menu-hint">{item.hint}</span>{/if}
              </button>
            {/if}
          {/each}
        </div>
      {/if}
    </div>
  {/each}
</div>
