/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Customizable key bindings for Palim.
 *
 * A binding maps a command to a key chord or a short sequence:
 *
 *   "ctrl+k"        one chord, modifiers joined with "+"
 *   "ctrl+shift+z"  modifier order is always ctrl, alt, shift
 *   "escape"        named keys are lowercase words
 *   "h", "G", ","   a single character, case included, no "shift+"
 *   "space"         the space bar on its own (the leader key)
 *   "space e"       a sequence: chords separated by one space
 *   "g g"           a sequence of two plain chords
 *
 * Scope decides where a binding is live. "global" bindings fire in
 * every mode; "normal" bindings fire only in Normal mode, where
 * plain characters do not insert text. Escape is global so it can
 * leave Insert mode, and it is exempt from conflict detection
 * because several surfaces also use it to dismiss themselves.
 */

export type CommandId =
  | "palette"
  | "newFile"
  | "openFile"
  | "openDirectory"
  | "save"
  | "saveAs"
  | "closeTab"
  | "undo"
  | "redo"
  | "selectAll"
  | "cut"
  | "copy"
  | "paste"
  | "find"
  | "replace"
  | "findNext"
  | "findPrevious"
  | "searchFolder"
  | "focusMode"
  | "filterLines"
  | "completion"
  | "hover"
  | "goToDefinition"
  | "renameSymbol"
  | "findReferences"
  | "codeActions"
  | "signatureHelp"
  | "followTail"
  | "splitRight"
  | "splitDown"
  | "openToSide"
  | "focusNextGroup"
  | "focusPreviousGroup"
  | "focusGroup1"
  | "focusGroup2"
  | "focusGroup3"
  | "closeGroup"
  | "settings"
  | "toggleTerminal"
  | "newTerminal"
  | "panelFiles"
  | "panelSearch"
  | "panelGit"
  | "panelLayers"
  | "panelOutline"
  | "normalMode"
  | "insertMode"
  | "appendMode"
  | "moveLeft"
  | "moveRight"
  | "moveUp"
  | "moveDown"
  | "wordForward"
  | "wordBack"
  | "goTop"
  | "goBottom"
  | "toggleSelect"
  | "deleteChar"
  | "undoNormal"
  | "redoNormal"
  | "leader";

export type BindingScope = "global" | "normal";

/** Commands that start or reveal a shell session. They are
 * execution-adjacent, so settings treat them like
 * terminal.shell: only user settings may bind them, and a
 * workspace binding is ignored with a diagnostic. A workspace
 * must never be able to put session creation on a plain key
 * the user presses for another reason. There is no
 * close-terminal command; closing is a panel action. */
export const TERMINAL_COMMANDS: ReadonlySet<CommandId> = new Set([
  "toggleTerminal",
  "newTerminal",
]);

export interface KeyBinding {
  command: CommandId;
  label: string;
  keys: string;
  scope: BindingScope;
}

/* The structural subset of KeyboardEvent the normalizer reads, so
 * callers can pass a DOM event or a plain object in tests. */
export interface KeyEventLike {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
  shiftKey: boolean;
}

export interface BindingConflict {
  /** "duplicate": the same keys bound twice. "shadowed": the
   * keys are a proper prefix of a longer binding, so the
   * shorter binding never fires where the scopes overlap;
   * dispatch waits for the longer sequence instead. */
  kind: "duplicate" | "shadowed";
  /** The duplicated keys, or the shadowed shorter keys. */
  keys: string;
  /** Where the conflict is live: the overlap of the scopes. A
   * global and a normal binding overlap only in Normal mode. */
  scope: BindingScope;
  /** Duplicate: every command on the keys. Shadowed: the
   * shadowed command first, then the shadowing commands. */
  commands: CommandId[];
  /** Shadowed only: the longer keys doing the shadowing. */
  shadowingKeys?: string[];
}

export const COMMAND_IDS: readonly CommandId[] = [
  "palette",
  "newFile",
  "openFile",
  "openDirectory",
  "save",
  "saveAs",
  "closeTab",
  "undo",
  "redo",
  "selectAll",
  "cut",
  "copy",
  "paste",
  "find",
  "replace",
  "findNext",
  "findPrevious",
  "searchFolder",
  "focusMode",
  "filterLines",
  "completion",
  "hover",
  "goToDefinition",
  "renameSymbol",
  "findReferences",
  "codeActions",
  "signatureHelp",
  "followTail",
  "splitRight",
  "splitDown",
  "openToSide",
  "focusNextGroup",
  "focusPreviousGroup",
  "focusGroup1",
  "focusGroup2",
  "focusGroup3",
  "closeGroup",
  "settings",
  "toggleTerminal",
  "newTerminal",
  "panelFiles",
  "panelSearch",
  "panelGit",
  "panelLayers",
  "panelOutline",
  "normalMode",
  "insertMode",
  "appendMode",
  "moveLeft",
  "moveRight",
  "moveUp",
  "moveDown",
  "wordForward",
  "wordBack",
  "goTop",
  "goBottom",
  "toggleSelect",
  "deleteChar",
  "undoNormal",
  "redoNormal",
  "leader",
];

/* Treat as immutable; copy with mergeBindings(saved) or a map over
 * the entries before editing. Order is the Settings display order:
 * global commands first, then leader sequences, then Normal mode. */
export const DEFAULT_BINDINGS: KeyBinding[] = [
  { command: "palette", label: "Command palette", keys: "ctrl+k", scope: "global" },
  { command: "newFile", label: "New file", keys: "ctrl+n", scope: "global" },
  { command: "openFile", label: "Open file", keys: "ctrl+o", scope: "global" },
  { command: "openDirectory", label: "Open directory", keys: "ctrl+shift+o", scope: "global" },
  { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
  { command: "saveAs", label: "Save as", keys: "ctrl+shift+s", scope: "global" },
  { command: "closeTab", label: "Close tab", keys: "ctrl+w", scope: "global" },
  { command: "undo", label: "Undo", keys: "ctrl+z", scope: "global" },
  { command: "redo", label: "Redo", keys: "ctrl+shift+z", scope: "global" },
  { command: "selectAll", label: "Select all", keys: "ctrl+a", scope: "global" },
  { command: "cut", label: "Cut", keys: "ctrl+x", scope: "global" },
  { command: "copy", label: "Copy", keys: "ctrl+c", scope: "global" },
  { command: "paste", label: "Paste", keys: "ctrl+v", scope: "global" },
  { command: "find", label: "Find", keys: "ctrl+f", scope: "global" },
  { command: "replace", label: "Replace", keys: "ctrl+h", scope: "global" },
  { command: "findNext", label: "Find next", keys: "ctrl+g", scope: "global" },
  { command: "findPrevious", label: "Find previous", keys: "ctrl+shift+g", scope: "global" },
  { command: "searchFolder", label: "Search in folder", keys: "ctrl+shift+f", scope: "global" },
  { command: "focusMode", label: "Focus mode", keys: "ctrl+alt+f", scope: "global" },
  { command: "filterLines", label: "Filter lines", keys: "ctrl+shift+l", scope: "global" },
  { command: "completion", label: "Completion", keys: "ctrl+space", scope: "global" },
  { command: "hover", label: "Hover", keys: "ctrl+shift+h", scope: "global" },
  { command: "goToDefinition", label: "Go to definition", keys: "f12", scope: "global" },
  { command: "renameSymbol", label: "Rename symbol", keys: "f2", scope: "global" },
  { command: "findReferences", label: "Find references", keys: "shift+f12", scope: "global" },
  { command: "codeActions", label: "Code actions", keys: "ctrl+.", scope: "global" },
  { command: "signatureHelp", label: "Signature help", keys: "ctrl+shift+space", scope: "global" },
  { command: "splitRight", label: "Split editor right", keys: "ctrl+\\", scope: "global" },
  { command: "splitDown", label: "Split editor down", keys: "ctrl+alt+\\", scope: "global" },
  { command: "openToSide", label: "Open to side", keys: "ctrl+alt+o", scope: "global" },
  { command: "focusNextGroup", label: "Focus next editor group", keys: "ctrl+alt+arrowright", scope: "global" },
  { command: "focusPreviousGroup", label: "Focus previous editor group", keys: "ctrl+alt+arrowleft", scope: "global" },
  { command: "focusGroup1", label: "Focus editor group 1", keys: "ctrl+1", scope: "global" },
  { command: "focusGroup2", label: "Focus editor group 2", keys: "ctrl+2", scope: "global" },
  { command: "focusGroup3", label: "Focus editor group 3", keys: "ctrl+3", scope: "global" },
  { command: "closeGroup", label: "Close editor group", keys: "ctrl+alt+w", scope: "global" },
  { command: "settings", label: "Settings", keys: "ctrl+,", scope: "global" },
  { command: "toggleTerminal", label: "Toggle terminal", keys: "ctrl+`", scope: "global" },
  { command: "newTerminal", label: "New terminal", keys: "ctrl+alt+`", scope: "global" },
  { command: "normalMode", label: "Normal mode", keys: "escape", scope: "global" },
  { command: "panelFiles", label: "Files panel", keys: "space e", scope: "normal" },
  { command: "panelSearch", label: "Search panel", keys: "space s", scope: "normal" },
  { command: "panelGit", label: "Git panel", keys: "space g", scope: "normal" },
  { command: "panelLayers", label: "Layers panel", keys: "space l", scope: "normal" },
  { command: "panelOutline", label: "Outline panel", keys: "space o", scope: "normal" },
  { command: "followTail", label: "Follow tail", keys: "space t", scope: "normal" },
  { command: "leader", label: "Leader", keys: "space", scope: "normal" },
  { command: "insertMode", label: "Insert mode", keys: "i", scope: "normal" },
  { command: "appendMode", label: "Append", keys: "a", scope: "normal" },
  { command: "moveLeft", label: "Move left", keys: "h", scope: "normal" },
  { command: "moveRight", label: "Move right", keys: "l", scope: "normal" },
  { command: "moveUp", label: "Move up", keys: "k", scope: "normal" },
  { command: "moveDown", label: "Move down", keys: "j", scope: "normal" },
  { command: "wordForward", label: "Word forward", keys: "w", scope: "normal" },
  { command: "wordBack", label: "Word back", keys: "b", scope: "normal" },
  { command: "goTop", label: "Go to top", keys: "g g", scope: "normal" },
  { command: "goBottom", label: "Go to bottom", keys: "G", scope: "normal" },
  { command: "toggleSelect", label: "Toggle selection", keys: "v", scope: "normal" },
  { command: "deleteChar", label: "Delete character", keys: "x", scope: "normal" },
  { command: "undoNormal", label: "Undo (Normal)", keys: "u", scope: "normal" },
  { command: "redoNormal", label: "Redo (Normal)", keys: "ctrl+r", scope: "normal" },
];

const MODIFIER_KEYS = new Set(["control", "shift", "alt", "meta"]);

/* Named DOM keys mapped to the stored spelling. Anything else with
 * length over one is lowercased as-is (arrowleft, f5, dead, ...). */
const NAMED_KEYS: Record<string, string> = {
  " ": "space",
  spacebar: "space",
  esc: "escape",
  escape: "escape",
  enter: "enter",
  tab: "tab",
  backspace: "backspace",
  delete: "delete",
  home: "home",
  end: "end",
  pageup: "pageup",
  pagedown: "pagedown",
  arrowleft: "arrowleft",
  arrowright: "arrowright",
  arrowup: "arrowup",
  arrowdown: "arrowdown",
};

/**
 * Normalize a keyboard event to the stored keys format.
 *
 * Ctrl and Meta both become "ctrl", so one binding serves every
 * platform. Shift is spelled out only when another modifier is
 * present or the key is a named key: Shift+G is "G", never
 * "shift+g", while Ctrl+Shift+Z is "ctrl+shift+z". A lone modifier
 * press yields "" so capture UIs can ignore it.
 */
export function eventToKeys(event: KeyEventLike): string {
  const raw = event.key;
  if (MODIFIER_KEYS.has(raw.toLowerCase())) return "";

  const ctrl = event.ctrlKey || event.metaKey;
  const alt = event.altKey;

  let key: string;
  let shift = false;
  if (raw.length === 1 && raw !== " ") {
    if (ctrl || alt) {
      /* With a modifier held, the letter case carries no meaning;
       * Shift becomes an explicit modifier instead. Symbols keep
       * the produced character ("," stays "," under Ctrl). */
      key = raw.toLowerCase();
      shift = event.shiftKey;
    } else {
      /* The character already encodes Shift: "G", "$", "?". */
      key = raw;
    }
  } else {
    key = NAMED_KEYS[raw.toLowerCase()] ?? raw.toLowerCase();
    shift = event.shiftKey;
  }

  const parts: string[] = [];
  if (ctrl) parts.push("ctrl");
  if (alt) parts.push("alt");
  if (shift) parts.push("shift");
  parts.push(key);
  return parts.join("+");
}

/**
 * Canonicalize a stored keys string: trim, collapse sequence
 * whitespace, lowercase modifiers and named keys, order modifiers
 * ctrl/alt/shift. Single characters keep their case ("G" stays).
 * Returns "" when the shape is not a usable binding.
 */
export function normalizeKeys(keys: string): string {
  const chords = keys.trim().split(/\s+/).filter(Boolean);
  if (chords.length === 0) return "";
  const normalized: string[] = [];
  for (const chord of chords) {
    const parts = chord.split("+").filter(Boolean);
    const key = parts.pop();
    if (key === undefined) return "";
    const modifiers = parts.map((part) => part.toLowerCase());
    if (modifiers.some((part) => !["ctrl", "alt", "shift", "meta"].includes(part))) {
      return "";
    }
    const ordered: string[] = [];
    if (modifiers.includes("ctrl") || modifiers.includes("meta")) ordered.push("ctrl");
    if (modifiers.includes("alt")) ordered.push("alt");
    if (modifiers.includes("shift")) ordered.push("shift");
    /* Beside a modifier, letter case carries no meaning and the
     * event normalizer lowercases it; a bare character keeps its
     * case, so "G" and "g" stay distinct bindings. */
    ordered.push(
      key.length === 1
        ? ordered.length > 0
          ? key.toLowerCase()
          : key
        : (NAMED_KEYS[key.toLowerCase()] ?? key.toLowerCase()),
    );
    normalized.push(ordered.join("+"));
  }
  return normalized.join(" ");
}

/* Named keys a binding may use beside single characters. The
 * event normalizer can produce more (dead keys, media keys), but a
 * stored binding naming one is a typo, not a feature. */
const BINDABLE_NAMED_KEYS: ReadonlySet<string> = new Set([
  "space",
  "escape",
  "enter",
  "tab",
  "backspace",
  "delete",
  "home",
  "end",
  "pageup",
  "pagedown",
  "arrowleft",
  "arrowright",
  "arrowup",
  "arrowdown",
]);

/** Most chords in one binding sequence. Dispatch, capture,
 * and validation all honor this one bound. */
export const MAX_SEQUENCE_CHORDS = 3;

/** How long a pending sequence prefix waits for its next
 * chord. After this the prefix is forgotten and the next key
 * is read fresh, so a stale prefix never eats a later
 * Ctrl+C. */
export const SEQUENCE_TIMEOUT_MS = 1000;

/** True when a pending prefix started at `startedAt` has
 * expired by `now` (both millisecond timestamps). */
export function isSequenceExpired(startedAt: number, now: number): boolean {
  return now - startedAt >= SEQUENCE_TIMEOUT_MS;
}

/**
 * Why a stored keys string is not a usable binding, or null when
 * it is. Settings diagnostics surface this verbatim, so messages
 * name the offending chord: unknown modifier, duplicated
 * modifier, unknown named key ("banana" is not a key), or an
 * empty sequence.
 */
export function validateKeys(keys: string): string | null {
  const chords = keys.trim().split(/\s+/).filter(Boolean);
  if (chords.length === 0) return "keys must not be empty";
  if (chords.length > MAX_SEQUENCE_CHORDS) {
    return `a binding is at most ${MAX_SEQUENCE_CHORDS} chords`;
  }
  for (const chord of chords) {
    const parts = chord.split("+");
    if (parts.some((part) => part === "")) {
      return `"${chord}" has an empty part`;
    }
    const key = parts[parts.length - 1] ?? "";
    const modifiers = parts.slice(0, -1).map((part) => part.toLowerCase());
    for (const modifier of modifiers) {
      if (!["ctrl", "alt", "shift", "meta"].includes(modifier)) {
        return `"${modifier}" is not a modifier (ctrl, alt, shift)`;
      }
    }
    const canonical = modifiers.map((modifier) =>
      modifier === "meta" ? "ctrl" : modifier,
    );
    if (new Set(canonical).size !== canonical.length) {
      return `"${chord}" repeats a modifier`;
    }
    if (key.length > 1) {
      const named = NAMED_KEYS[key.toLowerCase()] ?? key.toLowerCase();
      if (!BINDABLE_NAMED_KEYS.has(named) && !/^f([1-9]|1\d|2[0-4])$/.test(named)) {
        return `"${key}" is not a key name`;
      }
    }
  }
  return null;
}

/** True for "space e" and "g g"; false for "space", "ctrl+k", "". */
export function isSequence(keys: string): boolean {
  return keys.trim().split(/\s+/).filter(Boolean).length > 1;
}

const DISPLAY_NAMES: Record<string, string> = {
  ctrl: "Ctrl",
  alt: "Alt",
  shift: "Shift",
  escape: "Esc",
  space: "Space",
  enter: "Enter",
  tab: "Tab",
  backspace: "Backspace",
  delete: "Delete",
  home: "Home",
  end: "End",
  pageup: "PageUp",
  pagedown: "PageDown",
  arrowleft: "Left",
  arrowright: "Right",
  arrowup: "Up",
  arrowdown: "Down",
};

/**
 * Display form for menus and Settings: "Ctrl+K", "Ctrl+,",
 * "Space E", "g g", "G", "Esc". A letter after the leader reads
 * uppercase; other plain sequence letters keep their case.
 */
export function formatKeys(keys: string): string {
  const chords = keys.trim().split(/\s+/).filter(Boolean);
  return chords
    .map((chord, index) => {
      const parts = chord.split("+").filter(Boolean);
      return parts
        .map((part) => {
          const named = DISPLAY_NAMES[part.toLowerCase()];
          if (named !== undefined && part.length > 1) return named;
          if (part.length === 1 && /[a-z]/i.test(part)) {
            const afterLeader = index > 0 && chords[0] === "space";
            if (parts.length > 1 || afterLeader) return part.toUpperCase();
            return part;
          }
          return part;
        })
        .join("+");
    })
    .join(" ");
}

function scopeMatches(binding: KeyBinding, scope: BindingScope): boolean {
  return binding.scope === scope || binding.scope === "global";
}

/**
 * The binding for one chord or full sequence in a scope. A
 * scope-specific binding wins over a global one on the same keys,
 * although findConflicts reports that pairing as a conflict.
 */
export function findBinding(
  bindings: readonly KeyBinding[],
  keys: string,
  scope: BindingScope,
): KeyBinding | undefined {
  const wanted = normalizeKeys(keys);
  if (!wanted) return undefined;
  return (
    bindings.find((binding) => binding.keys === wanted && binding.scope === scope) ??
    bindings.find((binding) => binding.keys === wanted && scopeMatches(binding, scope))
  );
}

/**
 * True when some binding in scope starts with these chords and
 * continues past them, so the caller should wait for the next key
 * instead of firing or discarding the input.
 */
export function hasSequencePrefix(
  bindings: readonly KeyBinding[],
  keys: string,
  scope: BindingScope,
): boolean {
  const prefix = normalizeKeys(keys);
  if (!prefix) return false;
  return bindings.some(
    (binding) =>
      scopeMatches(binding, scope) &&
      isSequence(binding.keys) &&
      binding.keys.startsWith(`${prefix} `),
  );
}

/** The scope where two bindings are both live. Global fires
 * in both modes, so global and normal overlap in Normal. */
export function bindingOverlapScope(
  first: BindingScope,
  second: BindingScope,
): BindingScope {
  return first === second ? first : "normal";
}

export type SequenceStep =
  | { action: "dispatch"; binding: KeyBinding }
  | { action: "pending"; pending: string }
  | { action: "none" };

/**
 * One chord against a pending sequence prefix, generically:
 * a candidate that prefixes a longer accepted binding stays
 * pending (up to the three-chord bound), an exact accepted
 * binding dispatches, and anything else is "none" for the
 * caller to pass through or swallow. A prefix wins over an
 * exact binding on the same chords, which is why
 * findConflicts reports that shorter binding as shadowed.
 * `accept` restricts the bindings considered, for surfaces
 * that intercept only some commands. An empty chord is a lone
 * modifier press, the first half of a modified next chord: it
 * leaves a pending prefix pending instead of cancelling the
 * sequence the modifier is about to complete.
 */
export function sequenceStep(
  bindings: readonly KeyBinding[],
  pending: string,
  chord: string,
  scope: BindingScope,
  accept: (binding: KeyBinding) => boolean = () => true,
): SequenceStep {
  if (!chord) {
    return pending ? { action: "pending", pending } : { action: "none" };
  }
  const candidate = pending ? `${pending} ${chord}` : chord;
  const accepted = bindings.filter(
    (binding) => accept(binding) && scopeMatches(binding, scope),
  );
  if (
    candidate.split(" ").length < MAX_SEQUENCE_CHORDS &&
    accepted.some((binding) => binding.keys.startsWith(`${candidate} `))
  ) {
    return { action: "pending", pending: candidate };
  }
  const exact =
    accepted.find(
      (binding) => binding.keys === candidate && binding.scope === scope,
    ) ?? accepted.find((binding) => binding.keys === candidate);
  if (exact) return { action: "dispatch", binding: exact };
  return { action: "none" };
}

/**
 * Why one binding cannot always fire, in one line per
 * conflict, for the Settings panel: a duplicate, being
 * shadowed by a longer sequence, or shadowing a shorter
 * binding. The scope named is where the conflict is live:
 * a global binding shadowed only by a Normal-mode sequence
 * still fires in Insert mode, and the text says so instead
 * of claiming it never fires. Empty when the binding is
 * clean.
 */
export function conflictTextFor(
  bindings: readonly KeyBinding[],
  command: CommandId,
): string {
  const labels = new Map(bindings.map((binding) => [binding.command, binding.label]));
  const label = (other: CommandId): string => labels.get(other) ?? other;
  const where = (scope: BindingScope): string =>
    scope === "global" ? "both modes" : "Normal mode";
  const parts: string[] = [];
  for (const conflict of findConflicts(bindings)) {
    if (!conflict.commands.includes(command)) continue;
    if (conflict.kind === "duplicate") {
      const others = conflict.commands
        .filter((other) => other !== command)
        .map(label);
      parts.push(
        `Conflicts with ${others.join(", ")} in ${where(conflict.scope)}`,
      );
    } else if (conflict.commands[0] === command) {
      const by = (conflict.shadowingKeys ?? [])
        .map((keys) => formatKeys(keys))
        .join(", ");
      parts.push(
        `Shadowed by ${by} in ${where(conflict.scope)}; this binding never fires there`,
      );
    } else {
      const shadowed = conflict.commands[0];
      if (shadowed) {
        parts.push(
          `Shadows ${label(shadowed)} (${formatKeys(conflict.keys)}) in ${where(conflict.scope)}`,
        );
      }
    }
  }
  return parts.join("; ");
}

export function getBinding(
  bindings: readonly KeyBinding[],
  command: CommandId,
): KeyBinding | undefined {
  return bindings.find((binding) => binding.command === command);
}

/**
 * Bindings that cannot all fire where their scopes overlap:
 * duplicate keys, and a shorter binding shadowed by a longer
 * sequence it prefixes (dispatch waits for the sequence, so
 * the shorter binding never fires in the overlap). Exact
 * "escape" duplicates are exempt because several surfaces
 * also use it to dismiss themselves, and the leader command
 * is a pure prefix by design, so it is never shadowed.
 */
export function findConflicts(bindings: readonly KeyBinding[]): BindingConflict[] {
  const usable = bindings
    .map((binding) => ({ binding, keys: normalizeKeys(binding.keys) }))
    .filter((entry) => entry.keys !== "");
  const conflicts: BindingConflict[] = [];

  const byKeys = new Map<string, KeyBinding[]>();
  for (const { binding, keys } of usable) {
    if (keys === "escape") continue;
    const group = byKeys.get(keys) ?? [];
    group.push(binding);
    byKeys.set(keys, group);
  }
  for (const [keys, group] of byKeys) {
    if (group.length < 2) continue;
    const commands: CommandId[] = [];
    for (const binding of group) {
      if (!commands.includes(binding.command)) commands.push(binding.command);
    }
    if (commands.length < 2) continue;
    conflicts.push({
      kind: "duplicate",
      keys,
      scope: group.some((binding) => binding.scope === "normal")
        ? "normal"
        : "global",
      commands,
    });
  }

  for (const { binding: shorter, keys } of usable) {
    if (shorter.command === "leader") continue;
    const shadowing = usable.filter(
      ({ binding: longer, keys: longerKeys }) =>
        longer.command !== shorter.command &&
        longerKeys.startsWith(`${keys} `),
    );
    if (shadowing.length === 0) continue;
    const commands: CommandId[] = [shorter.command];
    const shadowingKeys: string[] = [];
    let scope: BindingScope = "normal";
    for (const { binding: longer, keys: longerKeys } of shadowing) {
      if (!commands.includes(longer.command)) commands.push(longer.command);
      if (!shadowingKeys.includes(longerKeys)) shadowingKeys.push(longerKeys);
      if (bindingOverlapScope(shorter.scope, longer.scope) === "global") {
        scope = "global";
      }
    }
    conflicts.push({
      kind: "shadowed",
      keys,
      scope,
      commands,
      shadowingKeys,
    });
  }
  return conflicts;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

interface SavedBinding {
  keys: string;
  scope?: BindingScope;
}

/* Accept the shapes Settings might persist: an array of
 * {command, keys, scope?} entries, or a record mapping a command
 * to its keys string or to a {keys, scope?} object. */
function readSaved(saved: unknown): Map<CommandId, SavedBinding> {
  const found = new Map<CommandId, SavedBinding>();
  const known = new Set<string>(COMMAND_IDS);
  const take = (command: unknown, value: unknown): void => {
    if (typeof command !== "string" || !known.has(command)) return;
    const id = command as CommandId;
    if (found.has(id)) return;
    if (typeof value === "string") {
      const keys = normalizeKeys(value);
      if (keys) found.set(id, { keys });
      return;
    }
    if (isRecord(value) && typeof value.keys === "string") {
      const keys = normalizeKeys(value.keys);
      if (!keys) return;
      const scope =
        value.scope === "global" || value.scope === "normal"
          ? value.scope
          : undefined;
      found.set(id, scope === undefined ? { keys } : { keys, scope });
    }
  };
  if (Array.isArray(saved)) {
    for (const entry of saved) {
      if (isRecord(entry)) take(entry.command, entry);
    }
  } else if (isRecord(saved)) {
    for (const [command, value] of Object.entries(saved)) take(command, value);
  }
  return found;
}

/**
 * Merge persisted bindings over the defaults. Unknown commands and
 * malformed entries are dropped, missing commands fall back to
 * their default, labels always come from the defaults, and the
 * result is a fresh array in default order with one entry per
 * command. Passing anything unusable yields the defaults.
 */
export function mergeBindings(saved: unknown): KeyBinding[] {
  const overrides = readSaved(saved);
  return DEFAULT_BINDINGS.map((fallback) => {
    const override = overrides.get(fallback.command);
    if (override === undefined) return { ...fallback };
    return {
      command: fallback.command,
      label: fallback.label,
      keys: override.keys,
      scope: override.scope ?? fallback.scope,
    };
  });
}
