/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  findConflicts,
  formatKeys,
  getBinding,
} from "@palim/keybindings";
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

  /** Why this binding cannot always fire, in one line per
   * conflict: a duplicate, being shadowed by a longer
   * sequence, or shadowing a shorter binding. Empty when the
   * binding is clean. */
  conflictText(command: CommandId): string {
    const labels = new Map(this.bindings.map((b) => [b.command, b.label]));
    const label = (other: CommandId): string => labels.get(other) ?? other;
    const parts: string[] = [];
    for (const conflict of findConflicts(this.bindings)) {
      if (!conflict.commands.includes(command)) continue;
      if (conflict.kind === "duplicate") {
        const others = conflict.commands
          .filter((other) => other !== command)
          .map(label);
        parts.push(`Conflicts with ${others.join(", ")}`);
      } else if (conflict.commands[0] === command) {
        const by = (conflict.shadowingKeys ?? [])
          .map((keys) => formatKeys(keys))
          .join(", ");
        parts.push(`Shadowed by ${by}; this binding never fires`);
      } else {
        const shadowed = conflict.commands[0];
        if (shadowed) {
          parts.push(
            `Shadows ${label(shadowed)} (${formatKeys(conflict.keys)})`,
          );
        }
      }
    }
    return parts.join("; ");
  }

  /** Which layer a binding came from: default, user, workspace. */
  sourceFor(command: CommandId): string {
    return settings.effective.bindingSources[command] ?? "default";
  }
}

export const keyBindings = new KeyBindingsStore();
