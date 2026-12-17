/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { findConflicts, formatKeys, getBinding } from "@palim/keybindings";
import type { CommandId, KeyBinding } from "@palim/keybindings";
import { settings } from "@/state/settings.svelte";

/* Key bindings are a view over settings.
 *
 * The effective list is defaults, then user settings
 * (~/.palim/settings.json), then workspace settings
 * (<workspace>/.palim/settings.json). Editing a binding in the
 * Settings UI writes the selected scope's document; editing the
 * JSON applies the same way. Dispatch and Settings read this
 * one list, so a rebind takes effect immediately. */

export class KeyBindingsStore {
  bindings: KeyBinding[] = $derived(settings.effective.keyBindings);
  /** True while Settings is capturing a new binding. */
  capturing = $state(false);

  conflicts: ReadonlySet<CommandId> = $derived(
    new Set(findConflicts(this.bindings).flatMap((c) => c.commands)),
  );

  /** Writes the binding to the selected settings scope. */
  setBinding(command: CommandId, keys: string): Promise<boolean> {
    const scope = this.bindingFor(command)?.scope ?? "global";
    return settings.updateKeyBinding(command, keys, scope);
  }

  /** Clears overrides in the selected settings scope. */
  resetBindings(): Promise<boolean> {
    return settings.resetKeyBindings();
  }

  bindingFor(command: CommandId): KeyBinding | undefined {
    return getBinding(this.bindings, command);
  }

  keysFor(command: CommandId): string {
    return this.bindingFor(command)?.keys ?? "";
  }

  hintFor(command: CommandId): string {
    const binding = this.bindingFor(command);
    if (!binding?.keys) return "";
    const keys = formatKeys(binding.keys);
    /* Normal-scope keys type text in Insert mode; say so. */
    return binding.scope === "normal" ? `${keys} (Normal)` : keys;
  }

  /** Labels of bindings this command conflicts with. */
  conflictsWith(command: CommandId): string[] {
    const labels = new Map(this.bindings.map((b) => [b.command, b.label]));
    return findConflicts(this.bindings)
      .filter((conflict) => conflict.commands.includes(command))
      .flatMap((conflict) =>
        conflict.commands
          .filter((other) => other !== command)
          .map((other) => labels.get(other) ?? other),
      );
  }

  /** Which layer a binding came from: default, user, workspace. */
  sourceFor(command: CommandId): string {
    return settings.effective.bindingSources[command] ?? "default";
  }
}

export const keyBindings = new KeyBindingsStore();
