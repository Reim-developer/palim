<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { eventToKeys, formatKeys, isSequence } from "@palim/keybindings";
  import type { BindingScope, CommandId } from "@palim/keybindings";
  import { focusEditor } from "@/lib/dom";
  import { keyBindings } from "@/state/keybindings.svelte";

  /* Key bindings, grouped by scope. Click a binding and press the
   * new keys; sequence bindings accept two keystrokes when the
   * first is the leader or "g". Esc cancels. Changes apply
   * immediately and persist locally. */

  interface Capture {
    command: CommandId;
    first: string | null;
  }

  let capture = $state<Capture | null>(null);

  function endCapture(): void {
    capture = null;
    keyBindings.capturing = false;
  }

  function startCapture(command: CommandId): void {
    capture = { command, first: null };
    keyBindings.capturing = true;
  }

  $effect(() => {
    if (!capture) return;
    const onKeyDown = (event: KeyboardEvent): void => {
      event.preventDefault();
      event.stopPropagation();
      const current = capture;
      if (!current) return;
      if (event.key === "Escape") {
        endCapture();
        return;
      }
      const chord = eventToKeys(event);
      if (!chord) return; // Lone modifier: keep waiting.
      const binding = keyBindings.bindingFor(current.command);
      if (
        !current.first &&
        binding &&
        isSequence(binding.keys) &&
        (chord === "space" || chord === "g")
      ) {
        capture = { command: current.command, first: chord };
        return;
      }
      const keys = current.first ? `${current.first} ${chord}` : chord;
      keyBindings.setBinding(current.command, keys);
      endCapture();
      focusEditor();
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () =>
      window.removeEventListener("keydown", onKeyDown, { capture: true });
  });

  const groups: { scope: BindingScope; title: string }[] = [
    { scope: "global", title: "Global" },
    { scope: "normal", title: "Normal" },
  ];
</script>

<div class="settings">
  <p class="panel-note settings-note">
    Bindings apply immediately and are saved locally. Click a binding, then
    press the new keys; Esc cancels.
  </p>
  {#each groups as group (group.scope)}
    <div class="settings-group">
      <div class="settings-section">{group.title}</div>
      {#each keyBindings.bindings.filter((b) => b.scope === group.scope) as binding (binding.command)}
        {@const capturing = capture?.command === binding.command}
        <div class="settings-row">
          <span class="settings-label">{binding.label}</span>
          <button
            class="settings-keys"
            class:capturing
            title="Click, then press the new keys. Esc cancels."
            onclick={() =>
              capturing ? endCapture() : startCapture(binding.command)}
          >
            {#if capturing}
              {capture?.first ? `${formatKeys(capture.first)} …` : "Press keys…"}
            {:else}
              <kbd>{formatKeys(binding.keys)}</kbd>
            {/if}
          </button>
          {#if keyBindings.conflicts.has(binding.command)}
            <span class="settings-conflict">Conflicts with another binding</span>
          {/if}
        </div>
      {/each}
    </div>
  {/each}
  <button
    class="text-btn settings-reset"
    onclick={() => {
      endCapture();
      keyBindings.resetBindings();
    }}
  >
    Reset all
  </button>
</div>
