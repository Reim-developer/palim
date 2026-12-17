<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";

  /* One context menu for the Files tree and the tab strip:
   * positioned at the pointer, clamped to the viewport,
   * keyboard navigable, dismissed by Esc or an outside click. */

  export interface ContextMenuItem {
    label: string;
    icon?: string;
    hint?: string;
    disabled?: boolean;
    danger?: boolean;
    separator?: boolean;
    action?: () => void;
  }

  let {
    x,
    y,
    items,
    onclose,
  }: {
    x: number;
    y: number;
    items: ContextMenuItem[];
    onclose: () => void;
  } = $props();

  let menuEl: HTMLDivElement | undefined = $state(undefined);
  let left = $derived(Math.min(x, Math.max(8, window.innerWidth - 248)));
  let top = $derived(
    Math.min(y, Math.max(8, window.innerHeight - items.length * 30 - 24)),
  );

  $effect(() => {
    menuEl
      ?.querySelector<HTMLButtonElement>("[data-menu-item]:not(:disabled)")
      ?.focus();
  });

  function run(item: ContextMenuItem): void {
    if (item.disabled) return;
    onclose();
    item.action?.();
  }

  function onKeyDown(event: KeyboardEvent): void {
    const buttons = [
      ...(menuEl?.querySelectorAll<HTMLButtonElement>(
        "[data-menu-item]:not(:disabled)",
      ) ?? []),
    ];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    if (event.key === "Escape") {
      event.preventDefault();
      onclose();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      buttons[(index + 1) % buttons.length]?.focus();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      buttons[(index - 1 + buttons.length) % buttons.length]?.focus();
    } else if (event.key === "Home") {
      event.preventDefault();
      buttons[0]?.focus();
    } else if (event.key === "End") {
      event.preventDefault();
      buttons[buttons.length - 1]?.focus();
    }
  }
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="menu-backdrop" onclick={onclose} oncontextmenu={(event) => { event.preventDefault(); onclose(); }}></div>
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  class="context-menu"
  role="menu"
  tabindex="-1"
  bind:this={menuEl}
  style:left="{left}px"
  style:top="{top}px"
  onkeydown={onKeyDown}
>
  {#each items as item, index (index)}
    {#if item.separator}
      <div class="menu-separator" role="separator"></div>
    {:else}
      <button
        type="button"
        class="menu-item"
        class:danger={item.danger}
        role="menuitem"
        data-menu-item
        disabled={item.disabled}
        onclick={() => run(item)}
      >
        {#if item.icon}
          <Icon name={item.icon as never} class="menu-icon" />
        {:else}
          <span class="menu-icon"></span>
        {/if}
        <span class="menu-label">{item.label}</span>
        {#if item.hint}<span class="menu-hint">{item.hint}</span>{/if}
      </button>
    {/if}
  {/each}
</div>
