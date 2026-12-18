/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import {
  DEFAULT_BINDINGS,
  SEQUENCE_TIMEOUT_MS,
  conflictTextFor,
  eventToKeys,
  findBinding,
  findConflicts,
  formatKeys,
  hasSequencePrefix,
  isSequence,
  isSequenceExpired,
  mergeBindings,
  normalizeKeys,
  sequenceStep,
  validateKeys,
} from "./index";
import type { KeyBinding, KeyEventLike } from "./index";

const event = (partial: Partial<KeyEventLike> & { key: string }): KeyEventLike => ({
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  ...partial,
});

describe("eventToKeys", () => {
  it("normalizes ctrl chords and treats meta as ctrl", () => {
    expect(eventToKeys(event({ key: "k", ctrlKey: true }))).toBe("ctrl+k");
    expect(eventToKeys(event({ key: "k", metaKey: true }))).toBe("ctrl+k");
    expect(eventToKeys(event({ key: ",", ctrlKey: true }))).toBe("ctrl+,");
    expect(eventToKeys(event({ key: "r", ctrlKey: true }))).toBe("ctrl+r");
  });

  it("spells shift out only beside another modifier", () => {
    expect(eventToKeys(event({ key: "Z", ctrlKey: true, shiftKey: true }))).toBe(
      "ctrl+shift+z",
    );
    expect(eventToKeys(event({ key: "F", ctrlKey: true, shiftKey: true }))).toBe(
      "ctrl+shift+f",
    );
    expect(eventToKeys(event({ key: "G", shiftKey: true }))).toBe("G");
    expect(eventToKeys(event({ key: "$", shiftKey: true }))).toBe("$");
    expect(eventToKeys(event({ key: "g" }))).toBe("g");
    expect(eventToKeys(event({ key: "h" }))).toBe("h");
  });

  it("names space, escape, and other named keys", () => {
    expect(eventToKeys(event({ key: " " }))).toBe("space");
    expect(eventToKeys(event({ key: "Escape" }))).toBe("escape");
    expect(eventToKeys(event({ key: "Tab", shiftKey: true }))).toBe("shift+tab");
    expect(eventToKeys(event({ key: "ArrowLeft" }))).toBe("arrowleft");
    expect(eventToKeys(event({ key: "Enter", ctrlKey: true }))).toBe("ctrl+enter");
  });

  it("ignores lone modifier presses", () => {
    expect(eventToKeys(event({ key: "Control", ctrlKey: true }))).toBe("");
    expect(eventToKeys(event({ key: "Shift", shiftKey: true }))).toBe("");
    expect(eventToKeys(event({ key: "Meta", metaKey: true }))).toBe("");
  });

  it("orders modifiers ctrl, alt, shift", () => {
    expect(
      eventToKeys(
        event({ key: "P", ctrlKey: true, altKey: true, shiftKey: true }),
      ),
    ).toBe("ctrl+alt+shift+p");
  });
});

describe("formatKeys and isSequence", () => {
  it("formats chords and sequences for display", () => {
    expect(formatKeys("ctrl+k")).toBe("Ctrl+K");
    expect(formatKeys("ctrl+shift+z")).toBe("Ctrl+Shift+Z");
    expect(formatKeys("ctrl+,")).toBe("Ctrl+,");
    expect(formatKeys("space e")).toBe("Space E");
    expect(formatKeys("space")).toBe("Space");
    expect(formatKeys("g g")).toBe("g g");
    expect(formatKeys("G")).toBe("G");
    expect(formatKeys("h")).toBe("h");
    expect(formatKeys("escape")).toBe("Esc");
  });

  it("recognizes sequences but not the leader alone", () => {
    expect(isSequence("space e")).toBe(true);
    expect(isSequence("g g")).toBe(true);
    expect(isSequence("space")).toBe(false);
    expect(isSequence("ctrl+k")).toBe(false);
    expect(isSequence("")).toBe(false);
  });

  it("canonicalizes stored keys", () => {
    expect(normalizeKeys(" Shift+Ctrl+K ")).toBe("ctrl+shift+k");
    expect(normalizeKeys("meta+s")).toBe("ctrl+s");
    expect(normalizeKeys("space  E")).toBe("space E");
    expect(normalizeKeys("Escape")).toBe("escape");
    expect(normalizeKeys("ctrl+banana+k")).toBe("");
    expect(normalizeKeys("")).toBe("");
  });
});

describe("findBinding and hasSequencePrefix", () => {
  it("matches global bindings inside normal scope", () => {
    expect(findBinding(DEFAULT_BINDINGS, "ctrl+k", "global")?.command).toBe(
      "palette",
    );
    expect(findBinding(DEFAULT_BINDINGS, "ctrl+s", "normal")?.command).toBe(
      "save",
    );
    expect(findBinding(DEFAULT_BINDINGS, "escape", "normal")?.command).toBe(
      "normalMode",
    );
  });

  it("keeps normal bindings out of global scope", () => {
    expect(findBinding(DEFAULT_BINDINGS, "h", "global")).toBeUndefined();
    expect(findBinding(DEFAULT_BINDINGS, "h", "normal")?.command).toBe(
      "moveLeft",
    );
    expect(findBinding(DEFAULT_BINDINGS, "space e", "normal")?.command).toBe(
      "panelFiles",
    );
    expect(findBinding(DEFAULT_BINDINGS, "ctrl+q", "global")).toBeUndefined();
  });

  it("detects pending sequence prefixes", () => {
    expect(hasSequencePrefix(DEFAULT_BINDINGS, "space", "normal")).toBe(true);
    expect(hasSequencePrefix(DEFAULT_BINDINGS, "g", "normal")).toBe(true);
    expect(hasSequencePrefix(DEFAULT_BINDINGS, "h", "normal")).toBe(false);
    expect(hasSequencePrefix(DEFAULT_BINDINGS, "space", "global")).toBe(false);
  });
});

describe("findConflicts", () => {
  it("reports no conflicts in the defaults", () => {
    expect(findConflicts(DEFAULT_BINDINGS)).toEqual([]);
  });

  it("flags duplicates in one scope and across global/normal", () => {
    const sameScope: KeyBinding[] = [
      { command: "moveLeft", label: "Move left", keys: "h", scope: "normal" },
      { command: "moveRight", label: "Move right", keys: "h", scope: "normal" },
    ];
    expect(findConflicts(sameScope)).toEqual([
      {
        kind: "duplicate",
        keys: "h",
        scope: "normal",
        commands: ["moveLeft", "moveRight"],
      },
    ]);

    const crossScope: KeyBinding[] = [
      { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
      { command: "leader", label: "Leader", keys: "ctrl+s", scope: "normal" },
    ];
    /* Global and normal overlap only in Normal mode, and the
     * report says so instead of claiming both modes. */
    expect(findConflicts(crossScope)).toEqual([
      {
        kind: "duplicate",
        keys: "ctrl+s",
        scope: "normal",
        commands: ["save", "leader"],
      },
    ]);
  });

  it("exempts escape and leader prefixes", () => {
    const bindings: KeyBinding[] = [
      { command: "normalMode", label: "Normal mode", keys: "escape", scope: "global" },
      { command: "leader", label: "Leader", keys: "escape", scope: "normal" },
      { command: "panelFiles", label: "Files panel", keys: "space", scope: "normal" },
      { command: "panelFiles", label: "Files panel", keys: "space e", scope: "normal" },
    ];
    expect(findConflicts(bindings)).toEqual([]);
  });
  it("reports a shorter binding shadowed by a longer sequence", () => {
    const bindings: KeyBinding[] = [
      { command: "moveLeft", label: "Move left", keys: "g", scope: "normal" },
      { command: "goTop", label: "Go to top", keys: "g g", scope: "normal" },
      { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
      {
        command: "saveAs",
        label: "Save as",
        keys: "ctrl+s ctrl+a",
        scope: "global",
      },
    ];
    expect(findConflicts(bindings)).toEqual([
      {
        kind: "shadowed",
        keys: "g",
        scope: "normal",
        commands: ["moveLeft", "goTop"],
        shadowingKeys: ["g g"],
      },
      {
        kind: "shadowed",
        keys: "ctrl+s",
        scope: "global",
        commands: ["save", "saveAs"],
        shadowingKeys: ["ctrl+s ctrl+a"],
      },
    ]);
  });
});

describe("conflictTextFor", () => {
  it("names the scope where shadowing is live", () => {
    /* A global shorter binding shadowed only by a Normal
     * sequence still fires in Insert mode; the panel text
     * must not claim it never fires. */
    const bindings: KeyBinding[] = [
      { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
      {
        command: "saveAs",
        label: "Save as",
        keys: "ctrl+s ctrl+a",
        scope: "normal",
      },
      { command: "palette", label: "Palette", keys: "ctrl+k", scope: "global" },
      { command: "find", label: "Find", keys: "ctrl+k", scope: "global" },
      { command: "moveLeft", label: "Move left", keys: "g", scope: "normal" },
      { command: "goTop", label: "Go to top", keys: "g g", scope: "normal" },
    ];
    expect(conflictTextFor(bindings, "save")).toBe(
      "Shadowed by Ctrl+S Ctrl+A in Normal mode; this binding never fires there",
    );
    expect(conflictTextFor(bindings, "saveAs")).toBe(
      "Shadows Save (Ctrl+S) in Normal mode",
    );
    expect(conflictTextFor(bindings, "palette")).toBe(
      "Conflicts with Find in both modes",
    );
    expect(conflictTextFor(bindings, "moveLeft")).toBe(
      "Shadowed by g g in Normal mode; this binding never fires there",
    );
    expect(conflictTextFor(bindings, "goTop")).toBe(
      "Shadows Move left (g) in Normal mode",
    );
  });
});

describe("sequenceStep", () => {
  const bindings: KeyBinding[] = [
    { command: "goTop", label: "Go to top", keys: "g g g", scope: "normal" },
    { command: "moveLeft", label: "Move left", keys: "g", scope: "normal" },
    { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
  ];

  it("walks a three-chord sequence chord by chord", () => {
    expect(sequenceStep(bindings, "", "g", "normal")).toEqual({
      action: "pending",
      pending: "g",
    });
    expect(sequenceStep(bindings, "g", "g", "normal")).toEqual({
      action: "pending",
      pending: "g g",
    });
    expect(sequenceStep(bindings, "g g", "g", "normal")).toEqual({
      action: "dispatch",
      binding: bindings[0],
    });
    expect(sequenceStep(bindings, "g", "x", "normal")).toEqual({
      action: "none",
    });
    expect(sequenceStep(bindings, "", "ctrl+s", "normal")).toEqual({
      action: "dispatch",
      binding: bindings[2],
    });
  });

  it("keeps a pending prefix across a lone modifier", () => {
    /* A modified second or third chord starts with a lone
     * modifier press (empty chord); it must not cancel the
     * sequence it is about to complete. */
    const modified: KeyBinding[] = [
      { command: "save", label: "Save", keys: "space ctrl+s", scope: "normal" },
      {
        command: "saveAs",
        label: "Save as",
        keys: "space t ctrl+shift+s",
        scope: "normal",
      },
    ];
    expect(sequenceStep(modified, "space", "", "normal")).toEqual({
      action: "pending",
      pending: "space",
    });
    expect(sequenceStep(modified, "space", "ctrl+s", "normal")).toEqual({
      action: "dispatch",
      binding: modified[0],
    });
    expect(sequenceStep(modified, "space t", "", "normal")).toEqual({
      action: "pending",
      pending: "space t",
    });
    expect(
      sequenceStep(modified, "space t", "ctrl+shift+s", "normal"),
    ).toEqual({ action: "dispatch", binding: modified[1] });
    /* No prefix, no pending: a lone modifier alone is nothing. */
    expect(sequenceStep(modified, "", "", "normal")).toEqual({
      action: "none",
    });
  });

  it("expires a pending prefix so a late key reads fresh", () => {
    expect(isSequenceExpired(1000, 1000 + SEQUENCE_TIMEOUT_MS - 1)).toBe(false);
    expect(isSequenceExpired(1000, 1000 + SEQUENCE_TIMEOUT_MS)).toBe(true);
  });
});

describe("mergeBindings", () => {
  it("returns the defaults for unusable input", () => {
    for (const saved of [undefined, null, 42, "ctrl+k", {}, []]) {
      const merged = mergeBindings(saved);
      expect(merged).toEqual(DEFAULT_BINDINGS);
      expect(merged).not.toBe(DEFAULT_BINDINGS);
    }
  });

  it("applies array overrides and fills the rest from defaults", () => {
    const merged = mergeBindings([
      { command: "palette", keys: "ctrl+p" },
      { command: "goBottom", keys: "shift+g" },
    ]);
    expect(merged).toHaveLength(DEFAULT_BINDINGS.length);
    expect(merged.find((b) => b.command === "palette")?.keys).toBe("ctrl+p");
    expect(merged.find((b) => b.command === "save")?.keys).toBe("ctrl+s");
    /* Labels and scopes survive from the defaults. */
    expect(merged.find((b) => b.command === "palette")?.label).toBe(
      "Command palette",
    );
    expect(merged.find((b) => b.command === "goBottom")?.scope).toBe("normal");
  });

  it("accepts a command-to-keys record", () => {
    const merged = mergeBindings({ settings: "ctrl+.", leader: { keys: "," } });
    expect(merged.find((b) => b.command === "settings")?.keys).toBe("ctrl+.");
    expect(merged.find((b) => b.command === "leader")?.keys).toBe(",");
  });

  it("drops unknown commands and malformed entries", () => {
    const merged = mergeBindings([
      { command: "explode", keys: "ctrl+x" },
      { command: "save", keys: "" },
      { command: "undo", keys: 7 },
      { command: "find", keys: "ctrl+banana+f" },
      "junk",
      null,
    ]);
    expect(merged).toEqual(DEFAULT_BINDINGS);
  });

  it("keeps the first entry per command and honors a saved scope", () => {
    const merged = mergeBindings([
      { command: "save", keys: "ctrl+w", scope: "normal" },
      { command: "save", keys: "ctrl+s" },
    ]);
    const save = merged.find((b) => b.command === "save");
    expect(save?.keys).toBe("ctrl+w");
    expect(save?.scope).toBe("normal");
  });

  it("does not mutate the defaults", () => {
    const merged = mergeBindings([{ command: "save", keys: "ctrl+w" }]);
    const first = merged[0];
    if (first) first.keys = "ctrl+q";
    expect(
      DEFAULT_BINDINGS.find((b) => b.command === "palette")?.keys,
    ).toBe("ctrl+k");
    expect(DEFAULT_BINDINGS.find((b) => b.command === "save")?.keys).toBe(
      "ctrl+s",
    );
  });
});

describe("validateKeys", () => {
  it("accepts chords, sequences, named keys, and function keys", () => {
    for (const keys of [
      "ctrl+k",
      "ctrl+shift+z",
      "space e",
      "g g",
      "G",
      ",",
      "escape",
      "shift+tab",
      "f5",
      "ctrl+f12",
    ]) {
      expect(validateKeys(keys), keys).toBeNull();
    }
  });

  it("names the problem in unusable bindings", () => {
    expect(validateKeys("")).toContain("empty");
    expect(validateKeys("ctrl+banana+k")).toContain("not a modifier");
    expect(validateKeys("banana")).toContain("not a key name");
    expect(validateKeys("ctrl+ctrl+k")).toContain("repeats");
    expect(validateKeys("ctrl+")).toContain("empty part");
    expect(validateKeys("a b c d")).toContain("at most 3 chords");
    expect(validateKeys("a b c")).toBeNull();
  });
});

describe("terminal bindings", () => {
  it("binds toggle and new terminal to backtick chords", () => {
    const toggle = DEFAULT_BINDINGS.find((b) => b.command === "toggleTerminal");
    const create = DEFAULT_BINDINGS.find((b) => b.command === "newTerminal");
    expect(toggle).toMatchObject({ keys: "ctrl+`", scope: "global" });
    expect(create).toMatchObject({ keys: "ctrl+alt+`", scope: "global" });
    expect(validateKeys("ctrl+`")).toBeNull();
    expect(eventToKeys(event({ key: "`", ctrlKey: true }))).toBe("ctrl+`");
    expect(eventToKeys(event({ key: "`", ctrlKey: true, altKey: true }))).toBe(
      "ctrl+alt+`",
    );
    expect(formatKeys("ctrl+`")).toBe("Ctrl+`");
  });
});
