/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  DEFAULT_BINDINGS,
  findConflicts,
  formatKeys,
  getBinding,
  mergeBindings,
} from "@palim/keybindings";
import type { CommandId, KeyBinding } from "@palim/keybindings";

/* User key bindings.
 *
 * Only overrides are persisted (command -> keys) under
 * "palim.keybindings.v1"; the effective list is mergeBindings over
 * the defaults, so new commands in a later version arrive with
 * their default keys instead of vanishing from a saved snapshot.
 * Changes apply immediately: dispatch and Settings read the same
 * list. */

const STORAGE_KEY = "palim.keybindings.v1";

function loadBindings(): KeyBinding[] {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    return mergeBindings(raw ? (JSON.parse(raw) as unknown) : null);
  } catch {
    return mergeBindings(null);
  }
}

export class KeyBindingsStore {
  bindings = $state<KeyBinding[]>(loadBindings());
  /** True while Settings is capturing a new binding. */
  capturing = $state(false);

  conflicts: ReadonlySet<CommandId> = $derived(
    new Set(findConflicts(this.bindings).flatMap((c) => c.commands)),
  );

  setBinding(command: CommandId, keys: string): void {
    this.bindings = this.bindings.map((binding) =>
      binding.command === command ? { ...binding, keys } : binding,
    );
    this.#persist();
  }

  resetBindings(): void {
    this.bindings = mergeBindings(null);
    try {
      window.localStorage.removeItem(STORAGE_KEY);
    } catch {
      /* Storage unavailable: defaults still apply this session. */
    }
  }

  bindingFor(command: CommandId): KeyBinding | undefined {
    return getBinding(this.bindings, command);
  }

  keysFor(command: CommandId): string {
    return this.bindingFor(command)?.keys ?? "";
  }

  hintFor(command: CommandId): string {
    const keys = this.keysFor(command);
    return keys ? formatKeys(keys) : "";
  }

  #persist(): void {
    const overrides: Partial<Record<CommandId, string>> = {};
    for (const binding of this.bindings) {
      const fallback = getBinding(DEFAULT_BINDINGS, binding.command);
      if (fallback && fallback.keys !== binding.keys) {
        overrides[binding.command] = binding.keys;
      }
    }
    try {
      if (Object.keys(overrides).length === 0) {
        window.localStorage.removeItem(STORAGE_KEY);
      } else {
        window.localStorage.setItem(STORAGE_KEY, JSON.stringify(overrides));
      }
    } catch {
      /* Storage unavailable (private mode): bindings still apply
       * for this session. */
    }
  }
}

export const keyBindings = new KeyBindingsStore();
