/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The settings schema, validation, merging, and text updates.
 *
 * One shape for both scopes:
 *
 *   {
 *       // JSONC: comments and trailing commas allowed.
 *       "editor": { "tabSize": 4, "insertSpaces": true },
 *       "keyBindings": [
 *           { "command": "palette", "keys": "ctrl+k" },
 *       ],
 *   }
 *
 * User settings live in ~/.palim/settings.json, workspace
 * settings in <workspace>/.palim/settings.json, and workspace
 * wins, with one exception: terminal.shell and terminal.args
 * name a program to execute, and the toggleTerminal and
 * newTerminal bindings start or reveal a session, so only
 * user settings may set them. A workspace value is ignored
 * with a diagnostic, and shell and arguments never compose
 * across layers.
 * Validation is built in rather than fetched from a schema
 * URL, so a typo is underlined the moment it is typed, offline,
 * with a "did you mean" suggestion. The same schema is shipped
 * as settings.schema.json for other editors.
 *
 * Lua is deliberately not a settings language. It is reserved
 * for a future plugin API, where code belongs; configuration
 * stays declarative JSONC that tools can validate and rewrite.
 */

import {
  COMMAND_IDS,
  DEFAULT_BINDINGS,
  TERMINAL_COMMANDS,
  bindingOverlapScope,
  getBinding,
  normalizeKeys,
  validateKeys,
} from "@palim/keybindings";
import type { BindingScope, CommandId, KeyBinding } from "@palim/keybindings";
import { applyEdits, modify } from "jsonc-parser";
import { distance } from "fastest-levenshtein";
import {
  capDiagnostics,
  diagnosticFactory,
  findProperty,
  parseJsonc,
} from "./jsonc";
import type {
  Diagnostic,
  DiagnosticFactory,
  JsonNode,
  JsonProperty,
} from "./jsonc";

export type SettingsScope = "user" | "workspace";

export interface EditorSettings {
  tabSize: number;
  insertSpaces: boolean;
}

export interface TerminalSettings {
  /** Shell program to run, exactly as written. User settings
   * only; a workspace value is ignored. Empty selects the
   * platform default: the user's shell on Unix, PowerShell
   * on Windows. */
  shell: string;
  /** Arguments passed to the shell, exactly as written. User
   * settings only; a workspace value is ignored. No flags are
   * added implicitly; a login shell is requested explicitly,
   * for example ["-l"]. */
  args: string[];
  /** Lines of terminal scrollback kept per session. */
  scrollback: number;
}

export interface SettingsKeyBinding {
  command: CommandId;
  keys: string;
  scope?: BindingScope;
}

export interface ParsedSettings {
  editor: Partial<EditorSettings>;
  terminal: Partial<TerminalSettings>;
  keyBindings: SettingsKeyBinding[];
  diagnostics: Diagnostic[];
  /** False when the text is not parseable JSONC at all. Callers
   * keep the last valid layer instead of dropping every setting
   * while the user is mid-keystroke. */
  validSyntax: boolean;
}

export interface SettingsLayer {
  /** Provenance label: "default", "user", "workspace", ... */
  source: string;
  settings: ParsedSettings;
}

export interface EffectiveSettings {
  editor: EditorSettings;
  editorSources: Record<keyof EditorSettings, string>;
  terminal: TerminalSettings;
  terminalSources: Record<keyof TerminalSettings, string>;
  keyBindings: KeyBinding[];
  bindingSources: Partial<Record<CommandId, string>>;
}

export const DEFAULT_EDITOR_SETTINGS: EditorSettings = {
  tabSize: 4,
  insertSpaces: true,
};

export const DEFAULT_TERMINAL_SETTINGS: TerminalSettings = {
  shell: "",
  args: [],
  scrollback: 5000,
};

/** Bounds the terminal settings validation enforces. The shell
 * argument bounds match the desktop backend, which refuses
 * more rather than truncating. Text length is measured in
 * UTF-8 bytes, as the backend measures it. */
export const TERMINAL_LIMITS = {
  maxArgs: 32,
  maxTextBytes: 4096,
  maxScrollback: 100000,
  /** Scrollback lines kept across all terminal sessions. */
  maxTotalScrollback: 100000,
} as const;

export const SETTINGS_TEMPLATE = `{
    // Palim settings (JSONC: comments and trailing commas allowed).
    // Workspace settings override user settings.
    "editor": {
        "tabSize": 4,
        "insertSpaces": true,
    },
    "terminal": {
        // User settings only: "shell": "/bin/zsh", "args": ["-l"],
        // A workspace shell or args value is ignored.
        "scrollback": 5000,
    },
    "keyBindings": [
        // { "command": "palette", "keys": "ctrl+k" },
        // toggleTerminal and newTerminal bind in user settings only.
    ],
}
`;

const ROOT_FIELDS = ["$schema", "editor", "terminal", "keyBindings"] as const;
const EDITOR_FIELDS = ["tabSize", "insertSpaces"] as const;
const TERMINAL_FIELDS = ["shell", "args", "scrollback"] as const;
const BINDING_FIELDS = ["command", "keys", "scope"] as const;
const SCOPES = ["global", "normal"] as const;

/* ---------------------------------------------------------------- */
/* Typo suggestions                                                  */
/* ---------------------------------------------------------------- */

/** The closest known spelling, when one is plausibly intended. */
export function suggest(value: string, known: readonly string[]): string | undefined {
  /* Known spellings are short; a very long unknown value has no
   * plausible suggestion and must not cost a quadratic edit
   * distance against every candidate. */
  if (value.length > 64) return undefined;
  let best: string | undefined;
  let bestDistance = Number.POSITIVE_INFINITY;
  const threshold = Math.max(1, Math.floor(value.length / 3));
  for (const candidate of known) {
    if (Math.abs(candidate.length - value.length) > threshold) continue;
    const candidateDistance = distance(value.toLowerCase(), candidate.toLowerCase());
    if (candidateDistance < bestDistance) {
      bestDistance = candidateDistance;
      best = candidate;
    }
  }
  return bestDistance <= threshold ? best : undefined;
}

function typoMessage(what: string, value: string, suggestion: string | undefined): string {
  return suggestion
    ? `Unknown ${what} "${value}". Did you mean "${suggestion}"?`
    : `Unknown ${what} "${value}"`;
}

/* ---------------------------------------------------------------- */
/* Validation                                                        */
/* ---------------------------------------------------------------- */

function kindName(node: JsonNode): string {
  return node.kind === "null" ? "null" : node.kind;
}

function validateEditor(
  make: DiagnosticFactory,
  node: JsonNode,
  diagnostics: Diagnostic[],
): Partial<EditorSettings> {
  const editor: Partial<EditorSettings> = {};
  if (node.kind !== "object" || !node.properties) {
    diagnostics.push(
      make(
        "error",
        `"editor" must be an object, not ${kindName(node)}`,
        node.start,
        node.end,
      ),
    );
    return editor;
  }
  for (const property of node.properties) {
    const value = property.value;
    switch (property.key) {
      case "tabSize": {
        if (
          value.kind !== "number" ||
          !Number.isInteger(value.value) ||
          (value.value as number) < 1 ||
          (value.value as number) > 16
        ) {
          diagnostics.push(
            make(
              "error",
              `"tabSize" must be an integer from 1 to 16`,
              value.start,
              value.end,
            ),
          );
        } else {
          editor.tabSize = value.value as number;
        }
        break;
      }
      case "insertSpaces": {
        if (value.kind !== "boolean") {
          diagnostics.push(
            make(
              "error",
              `"insertSpaces" must be true or false`,
              value.start,
              value.end,
            ),
          );
        } else {
          editor.insertSpaces = value.value as boolean;
        }
        break;
      }
      default: {
        const suggestion = suggest(property.key, EDITOR_FIELDS);
        diagnostics.push(
          make(
            "error",
            typoMessage("editor setting", property.key, suggestion),
            property.keyStart,
            property.keyEnd,
            suggestion,
          ),
        );
      }
    }
  }
  return editor;
}

/** Why a configured shell program or argument is unusable, or
 * null when it is usable. Existence is checked when the
 * terminal starts, where the error can name the path. Length
 * is UTF-8 bytes, matching the backend bound exactly. The
 * program is never trimmed: surrounding whitespace is an
 * error, not silently removed. Arguments keep their spaces. */
function shellTextProblem(
  what: string,
  value: string,
  isProgram = false,
): string | null {
  if (new TextEncoder().encode(value).length > TERMINAL_LIMITS.maxTextBytes) {
    return `"${what}" is too long`;
  }
  if (value.includes("\0")) {
    return `"${what}" must not contain a null character`;
  }
  if (isProgram && value !== value.trim()) {
    return `"${what}" must not have leading or trailing whitespace`;
  }
  return null;
}

function validateTerminal(
  make: DiagnosticFactory,
  scope: SettingsScope,
  node: JsonNode,
  diagnostics: Diagnostic[],
): Partial<TerminalSettings> {
  const terminal: Partial<TerminalSettings> = {};
  if (node.kind !== "object" || !node.properties) {
    diagnostics.push(
      make(
        "error",
        `"terminal" must be an object, not ${kindName(node)}`,
        node.start,
        node.end,
      ),
    );
    return terminal;
  }
  for (const property of node.properties) {
    const value = property.value;
    switch (property.key) {
      case "shell": {
        if (scope === "workspace") {
          diagnostics.push(
            make(
              "error",
              '"terminal.shell" can only be set in user settings; the workspace value is ignored',
              property.keyStart,
              value.end,
            ),
          );
          break;
        }
        if (value.kind !== "string") {
          diagnostics.push(
            make(
              "error",
              '"shell" must be a string path, or "" for the default shell',
              value.start,
              value.end,
            ),
          );
          break;
        }
        const problem = shellTextProblem("shell", value.value as string, true);
        if (problem) {
          diagnostics.push(
            make("error", problem, value.start, value.end),
          );
        } else {
          terminal.shell = value.value as string;
        }
        break;
      }
      case "args": {
        if (scope === "workspace") {
          diagnostics.push(
            make(
              "error",
              '"terminal.args" can only be set in user settings; the workspace value is ignored',
              property.keyStart,
              value.end,
            ),
          );
          break;
        }
        if (value.kind !== "array" || !value.items) {
          diagnostics.push(
            make(
              "error",
              '"args" must be an array of strings',
              value.start,
              value.end,
            ),
          );
          break;
        }
        if (value.items.length > TERMINAL_LIMITS.maxArgs) {
          diagnostics.push(
            make(
              "error",
              `"args" takes at most ${TERMINAL_LIMITS.maxArgs} arguments`,
              value.start,
              value.end,
            ),
          );
          break;
        }
        const args: string[] = [];
        let usable = true;
        for (const item of value.items) {
          if (item.kind !== "string") {
            diagnostics.push(
              make(
                "error",
                "Each shell argument must be a string",
                item.start,
                item.end,
              ),
            );
            usable = false;
            continue;
          }
          const problem = shellTextProblem("args", item.value as string);
          if (problem) {
            diagnostics.push(
              make("error", problem, item.start, item.end),
            );
            usable = false;
            continue;
          }
          args.push(item.value as string);
        }
        if (usable) terminal.args = args;
        break;
      }
      case "scrollback": {
        if (
          value.kind !== "number" ||
          !Number.isInteger(value.value) ||
          (value.value as number) < 0 ||
          (value.value as number) > TERMINAL_LIMITS.maxScrollback
        ) {
          diagnostics.push(
            make(
              "error",
              `"scrollback" must be an integer from 0 to ${TERMINAL_LIMITS.maxScrollback}`,
              value.start,
              value.end,
            ),
          );
        } else {
          terminal.scrollback = value.value as number;
        }
        break;
      }
      default: {
        const suggestion = suggest(property.key, TERMINAL_FIELDS);
        diagnostics.push(
          make(
            "error",
            typoMessage("terminal setting", property.key, suggestion),
            property.keyStart,
            property.keyEnd,
            suggestion,
          ),
        );
      }
    }
  }
  return terminal;
}

function validateKeyBindings(
  make: DiagnosticFactory,
  settingsScope: SettingsScope,
  node: JsonNode,
  diagnostics: Diagnostic[],
): SettingsKeyBinding[] {
  const bindings: SettingsKeyBinding[] = [];
  if (node.kind !== "array" || !node.items) {
    diagnostics.push(
      make(
        "error",
        `"keyBindings" must be an array, not ${kindName(node)}`,
        node.start,
        node.end,
      ),
    );
    return bindings;
  }
  const seenCommands = new Map<CommandId, JsonNode>();
  /* The entry currently in effect per command in this file.
   * Conflict checks compare against this bounded map (one
   * entry per command), never pairwise over every entry, and
   * a superseded duplicate cannot raise a false conflict. */
  const effectiveEntries = new Map<
    CommandId,
    { keys: string; scope: BindingScope }
  >();
  for (const item of node.items) {
    if (item.kind !== "object" || !item.properties) {
      diagnostics.push(
        make(
          "error",
          `A key binding must be an object like { "command": "palette", "keys": "ctrl+k" }`,
          item.start,
          item.end,
        ),
      );
      continue;
    }
    for (const property of item.properties) {
      if (!(BINDING_FIELDS as readonly string[]).includes(property.key)) {
        const suggestion = suggest(property.key, BINDING_FIELDS);
        diagnostics.push(
          make(
            "error",
            typoMessage("key binding field", property.key, suggestion),
            property.keyStart,
            property.keyEnd,
            suggestion,
          ),
        );
      }
    }
    const commandNode = findProperty(item, "command")?.value;
    const keysNode = findProperty(item, "keys")?.value;
    const scopeNode = findProperty(item, "scope")?.value;
    if (!commandNode || !keysNode) {
      const missing = !commandNode ? "command" : "keys";
      diagnostics.push(
        make(
          "error",
          `A key binding needs both "command" and "keys"; "${missing}" is missing`,
          item.start,
          item.end,
        ),
      );
      continue;
    }
    if (commandNode.kind !== "string") {
      diagnostics.push(
        make(
          "error",
          `"command" must be a string`,
          commandNode.start,
          commandNode.end,
        ),
      );
      continue;
    }
    const command = commandNode.value as string;
    if (!(COMMAND_IDS as readonly string[]).includes(command)) {
      const suggestion = suggest(command, COMMAND_IDS);
      diagnostics.push(
        make(
          "error",
          typoMessage("command", command, suggestion),
          commandNode.start,
          commandNode.end,
          suggestion,
        ),
      );
      continue;
    }
    if (
      settingsScope === "workspace" &&
      TERMINAL_COMMANDS.has(command as CommandId)
    ) {
      diagnostics.push(
        make(
          "error",
          `"${command}" can only be bound in user settings; the workspace binding is ignored`,
          commandNode.start,
          keysNode.end,
        ),
      );
      continue;
    }
    if (keysNode.kind !== "string") {
      diagnostics.push(
        make(
          "error",
          `"keys" must be a string like "ctrl+k" or "space e"`,
          keysNode.start,
          keysNode.end,
        ),
      );
      continue;
    }
    const rawKeys = keysNode.value as string;
    const keysProblem = validateKeys(rawKeys);
    if (keysProblem) {
      diagnostics.push(
        make(
          "error",
          `Invalid keys "${rawKeys}": ${keysProblem}`,
          keysNode.start,
          keysNode.end,
        ),
      );
      continue;
    }
    let scope: BindingScope | undefined;
    if (scopeNode) {
      if (
        scopeNode.kind !== "string" ||
        !(SCOPES as readonly string[]).includes(scopeNode.value as string)
      ) {
        const raw = scopeNode.kind === "string" ? (scopeNode.value as string) : "";
        const suggestion = raw ? suggest(raw, SCOPES) : undefined;
        diagnostics.push(
          make(
            "error",
            suggestion
              ? `Unknown scope "${raw}". Did you mean "${suggestion}"?`
              : `"scope" must be "global" or "normal"`,
            scopeNode.start,
            scopeNode.end,
            suggestion,
          ),
        );
        continue;
      }
      scope = scopeNode.value as BindingScope;
    }
    const id = command as CommandId;
    const keys = normalizeKeys(rawKeys);
    if (seenCommands.has(id)) {
      diagnostics.push(
        make(
          "warning",
          `Duplicate binding for "${id}"; the later entry wins`,
          item.start,
          item.end,
        ),
      );
    }
    seenCommands.set(id, item);
    const effectiveScope =
      scope ?? getBinding(DEFAULT_BINDINGS, id)?.scope ?? "global";
    for (const [other, entry] of effectiveEntries) {
      if (other === id) continue;
      const overlap = bindingOverlapScope(effectiveScope, entry.scope);
      if (entry.keys === keys && keys !== "escape") {
        diagnostics.push(
          make(
            "warning",
            `"${keys}" is also bound to "${other}" in ${overlap} scope`,
            keysNode.start,
            keysNode.end,
          ),
        );
      } else if (entry.keys.startsWith(`${keys} `) && id !== "leader") {
        diagnostics.push(
          make(
            "warning",
            `"${keys}" for "${id}" is shadowed by "${entry.keys}" for "${other}" in ${overlap} scope; the shorter binding never fires there`,
            keysNode.start,
            keysNode.end,
          ),
        );
      } else if (keys.startsWith(`${entry.keys} `) && other !== "leader") {
        diagnostics.push(
          make(
            "warning",
            `"${entry.keys}" for "${other}" is shadowed by "${keys}" for "${id}" in ${overlap} scope; the shorter binding never fires there`,
            keysNode.start,
            keysNode.end,
          ),
        );
      }
    }
    effectiveEntries.set(id, { keys, scope: effectiveScope });
    bindings.push(
      scope === undefined ? { command: id, keys } : { command: id, keys, scope },
    );
  }
  return bindings;
}

/**
 * Parses and validates one settings document. Valid entries are
 * returned even when siblings have errors, so one typo does not
 * disable the rest of the file. A syntax error returns no entries
 * and `validSyntax: false`. The scope decides whether
 * terminal.shell and terminal.args may take effect: user only.
 */
export function parseSettings(
  text: string,
  scope: SettingsScope = "user",
): ParsedSettings {
  const make = diagnosticFactory(text);
  const { root, diagnostics } = parseJsonc(text);
  if (!root) {
    return {
      editor: {},
      terminal: {},
      keyBindings: [],
      diagnostics,
      validSyntax: diagnostics.length === 0,
    };
  }
  if (root.kind !== "object" || !root.properties) {
    diagnostics.push(
      make(
        "error",
        `Settings must be an object, not ${kindName(root)}`,
        root.start,
        root.end,
      ),
    );
    diagnostics.sort((a, b) => a.start - b.start);
    return {
      editor: {},
      terminal: {},
      keyBindings: [],
      /* Capped like every other return: the parse diagnostics
       * may already fill the cap, and the root diagnostic must
       * not become the five hundred and first. */
      diagnostics: capDiagnostics(diagnostics),
      validSyntax: true,
    };
  }
  let editor: Partial<EditorSettings> = {};
  let terminal: Partial<TerminalSettings> = {};
  let keyBindings: SettingsKeyBinding[] = [];
  for (const property of root.properties) {
    switch (property.key) {
      case "$schema": {
        if (property.value.kind !== "string") {
          diagnostics.push(
            make(
              "error",
              `"$schema" must be a string`,
              property.value.start,
              property.value.end,
            ),
          );
        }
        break;
      }
      case "editor":
        editor = validateEditor(make, property.value, diagnostics);
        break;
      case "terminal":
        terminal = validateTerminal(make, scope, property.value, diagnostics);
        break;
      case "keyBindings":
        keyBindings = validateKeyBindings(make, scope, property.value, diagnostics);
        break;
      default: {
        const suggestion = suggest(property.key, ROOT_FIELDS);
        diagnostics.push(
          make(
            "error",
            typoMessage("setting", property.key, suggestion),
            property.keyStart,
            property.keyEnd,
            suggestion,
          ),
        );
      }
    }
  }
  diagnostics.sort((a, b) => a.start - b.start);
  return {
    editor,
    terminal,
    keyBindings,
    diagnostics: capDiagnostics(diagnostics),
    validSyntax: true,
  };
}

/* ---------------------------------------------------------------- */
/* Merging                                                           */
/* ---------------------------------------------------------------- */

/**
 * Merges layers in order over the defaults: later layers win.
 * The app passes user then workspace, so workspace overrides
 * user, and both override the built-in defaults, except
 * terminal.shell, terminal.args, and the terminal command
 * bindings: a workspace layer never supplies them, so a
 * program and its arguments cannot compose across layers and
 * a workspace cannot rebind session creation. Key bindings
 * override per command; commands no layer mentions keep their
 * default keys. Sources record which layer each value came from,
 * for the Settings UI provenance labels.
 */
export function mergeSettings(layers: readonly SettingsLayer[]): EffectiveSettings {
  const editor: EditorSettings = { ...DEFAULT_EDITOR_SETTINGS };
  const editorSources: Record<keyof EditorSettings, string> = {
    tabSize: "default",
    insertSpaces: "default",
  };
  const terminal: TerminalSettings = {
    ...DEFAULT_TERMINAL_SETTINGS,
    args: [...DEFAULT_TERMINAL_SETTINGS.args],
  };
  const terminalSources: Record<keyof TerminalSettings, string> = {
    shell: "default",
    args: "default",
    scrollback: "default",
  };
  const byCommand = new Map<CommandId, KeyBinding>(
    DEFAULT_BINDINGS.map((binding) => [binding.command, { ...binding }]),
  );
  const bindingSources: Partial<Record<CommandId, string>> = {};
  for (const binding of DEFAULT_BINDINGS) bindingSources[binding.command] = "default";

  for (const layer of layers) {
    if (layer.settings.editor.tabSize !== undefined) {
      editor.tabSize = layer.settings.editor.tabSize;
      editorSources.tabSize = layer.source;
    }
    if (layer.settings.editor.insertSpaces !== undefined) {
      editor.insertSpaces = layer.settings.editor.insertSpaces;
      editorSources.insertSpaces = layer.source;
    }
    if (layer.source !== "workspace" && layer.settings.terminal.shell !== undefined) {
      terminal.shell = layer.settings.terminal.shell;
      terminalSources.shell = layer.source;
    }
    if (layer.source !== "workspace" && layer.settings.terminal.args !== undefined) {
      terminal.args = [...layer.settings.terminal.args];
      terminalSources.args = layer.source;
    }
    if (layer.settings.terminal.scrollback !== undefined) {
      terminal.scrollback = layer.settings.terminal.scrollback;
      terminalSources.scrollback = layer.source;
    }
    for (const entry of layer.settings.keyBindings) {
      if (layer.source === "workspace" && TERMINAL_COMMANDS.has(entry.command)) {
        continue;
      }
      const current = byCommand.get(entry.command);
      if (!current) continue;
      byCommand.set(entry.command, {
        command: entry.command,
        label: current.label,
        keys: entry.keys,
        scope: entry.scope ?? current.scope,
      });
      bindingSources[entry.command] = layer.source;
    }
  }
  return {
    editor,
    editorSources,
    terminal,
    terminalSources,
    keyBindings: DEFAULT_BINDINGS.map(
      (binding) => byCommand.get(binding.command) ?? { ...binding },
    ),
    bindingSources,
  };
}

/* ---------------------------------------------------------------- */
/* Rewriting one value, preserving comments and formatting           */
/* ---------------------------------------------------------------- */

/* Comment-preserving edits are jsonc-parser's modify/applyEdits,
 * the same machinery VS Code uses for settings.json. Palim only
 * chooses the JSON path and value; formatting follows the file's
 * existing indent and line ending. */

function formattingOptions(text: string): {
  tabSize: number;
  insertSpaces: boolean;
  eol: string;
} {
  const indent = /\n([ \t]+)"/.exec(text)?.[1] ?? "    ";
  return {
    tabSize: indent.includes("\t") ? 4 : Math.max(1, indent.length),
    insertSpaces: !indent.includes("\t"),
    eol: text.includes("\r\n") ? "\r\n" : "\n",
  };
}

function modifyText(
  text: string,
  path: (string | number)[],
  value: unknown,
  isArrayInsertion = false,
): string {
  return applyEdits(
    text,
    modify(text, path, value, {
      formattingOptions: formattingOptions(text),
      isArrayInsertion,
    }),
  );
}

function parseForUpdate(text: string): JsonNode {
  const { root, diagnostics } = parseJsonc(text);
  const syntax = diagnostics.find((diagnostic) => diagnostic.severity === "error");
  if (syntax) {
    throw new Error(
      `Settings file has a syntax error (line ${syntax.line + 1}): ${syntax.message}. Fix it before using the Settings UI.`,
    );
  }
  if (!root) {
    throw new Error("Settings file is empty; reopen it to create the template.");
  }
  if (root.kind !== "object") {
    throw new Error("Settings root must be an object; fix the file before using the Settings UI.");
  }
  return root;
}

/**
 * Sets one key binding in settings text, preserving comments and
 * formatting. An existing entry for the command is updated in
 * place; a new entry is appended to `keyBindings`, creating the
 * array when absent.
 */
export function setKeyBindingInText(text: string, entry: SettingsKeyBinding): string {
  const root = parseForUpdate(text);
  const arrayProperty = findProperty(root, "keyBindings");
  if (!arrayProperty) {
    return modifyText(text, ["keyBindings"], [entry]);
  }
  const array = arrayProperty.value;
  if (array.kind !== "array" || !array.items) {
    throw new Error('"keyBindings" is not an array; fix the file before using the Settings UI.');
  }
  const index = array.items.findIndex((item) => {
    const command = findProperty(item, "command")?.value;
    return command?.kind === "string" && command.value === entry.command;
  });
  if (index === -1) {
    return modifyText(text, ["keyBindings", array.items.length], entry, true);
  }
  let next = modifyText(text, ["keyBindings", index, "keys"], entry.keys);
  if (entry.scope !== undefined) {
    next = modifyText(next, ["keyBindings", index, "scope"], entry.scope);
  }
  return next;
}

/** Clears every key binding override in settings text. */
export function clearKeyBindingsInText(text: string): string {
  parseForUpdate(text);
  return modifyText(text, ["keyBindings"], []);
}

/** Sets one `editor.*` value in settings text, preserving comments. */
export function setEditorSettingInText<K extends keyof EditorSettings>(
  text: string,
  key: K,
  value: EditorSettings[K],
): string {
  const root = parseForUpdate(text);
  const editorProperty = findProperty(root, "editor");
  if (editorProperty && editorProperty.value.kind !== "object") {
    throw new Error('"editor" is not an object; fix the file before using the Settings UI.');
  }
  return modifyText(text, ["editor", key], value);
}

/** Sets one `terminal.*` value in settings text, preserving comments. */
export function setTerminalSettingInText<K extends keyof TerminalSettings>(
  text: string,
  key: K,
  value: TerminalSettings[K],
): string {
  const root = parseForUpdate(text);
  const terminalProperty = findProperty(root, "terminal");
  if (terminalProperty && terminalProperty.value.kind !== "object") {
    throw new Error(
      '"terminal" is not an object; fix the file before using the Settings UI.',
    );
  }
  return modifyText(text, ["terminal", key], value);
}

/* ---------------------------------------------------------------- */
/* Paths                                                             */
/* ---------------------------------------------------------------- */

/** True for `.../.palim/settings.json` (user or workspace). */
export function isSettingsPath(path: string): boolean {
  const normalized = path.replace(/\\/g, "/");
  return (
    normalized.endsWith("/.palim/settings.json") ||
    normalized === ".palim/settings.json"
  );
}

/* ---------------------------------------------------------------- */
/* JSON Schema (mirrored in settings.schema.json)                    */
/* ---------------------------------------------------------------- */

export const SETTINGS_SCHEMA = {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  $id: "palim://schemas/settings.json",
  title: "Palim settings",
  description:
    "Palim settings (JSONC). User settings live in ~/.palim/settings.json; workspace settings in <workspace>/.palim/settings.json and override user settings.",
  type: "object",
  additionalProperties: false,
  properties: {
    $schema: { type: "string" },
    editor: {
      type: "object",
      additionalProperties: false,
      properties: {
        tabSize: {
          type: "integer",
          minimum: 1,
          maximum: 16,
          default: DEFAULT_EDITOR_SETTINGS.tabSize,
          description: "Spaces per tab stop when insertSpaces is on.",
        },
        insertSpaces: {
          type: "boolean",
          default: DEFAULT_EDITOR_SETTINGS.insertSpaces,
          description: "Insert spaces instead of a tab character.",
        },
      },
    },
    terminal: {
      type: "object",
      additionalProperties: false,
      properties: {
        shell: {
          type: "string",
          maxLength: TERMINAL_LIMITS.maxTextBytes,
          default: DEFAULT_TERMINAL_SETTINGS.shell,
          description:
            "Shell program to run, exactly as written. User settings only; a workspace value is ignored. At most 4096 UTF-8 bytes, with no leading or trailing whitespace. Empty selects the platform default: the user shell on Unix, PowerShell on Windows.",
        },
        args: {
          type: "array",
          maxItems: TERMINAL_LIMITS.maxArgs,
          items: { type: "string", maxLength: TERMINAL_LIMITS.maxTextBytes },
          default: [],
          description:
            'Arguments passed to the shell, exactly as written. User settings only; a workspace value is ignored. Each argument is at most 4096 UTF-8 bytes. No flags are added implicitly; request a login shell explicitly, for example ["-l"].',
        },
        scrollback: {
          type: "integer",
          minimum: 0,
          maximum: TERMINAL_LIMITS.maxScrollback,
          default: DEFAULT_TERMINAL_SETTINGS.scrollback,
          description:
            "Lines of terminal scrollback kept per session, within a total of 100000 lines across all sessions.",
        },
      },
    },
    keyBindings: {
      type: "array",
      description:
        "Key binding overrides. Later entries win; unlisted commands keep their default keys. toggleTerminal and newTerminal can only be bound in user settings; a workspace binding is ignored.",
      items: {
        type: "object",
        additionalProperties: false,
        required: ["command", "keys"],
        properties: {
          command: { type: "string", enum: [...COMMAND_IDS] },
          keys: {
            type: "string",
            description:
              'A chord ("ctrl+k") or sequence ("space e", "g g"). Modifiers: ctrl, alt, shift.',
          },
          scope: {
            type: "string",
            enum: [...SCOPES],
            description:
              "global fires in every mode; normal only in Normal mode. Defaults to the command's built-in scope.",
          },
        },
      },
    },
  },
} as const;

export type { Diagnostic, JsonNode, JsonProperty };
