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
 * wins. Validation is built in rather than fetched from a schema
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
  getBinding,
  normalizeKeys,
  validateKeys,
} from "@palim/keybindings";
import type { BindingScope, CommandId, KeyBinding } from "@palim/keybindings";
import { findProperty, makeDiagnostic, parseJsonc } from "./jsonc";
import type { Diagnostic, JsonNode, JsonProperty } from "./jsonc";

export type SettingsScope = "user" | "workspace";

export interface EditorSettings {
  tabSize: number;
  insertSpaces: boolean;
}

export interface SettingsKeyBinding {
  command: CommandId;
  keys: string;
  scope?: BindingScope;
}

export interface ParsedSettings {
  editor: Partial<EditorSettings>;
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
  keyBindings: KeyBinding[];
  bindingSources: Partial<Record<CommandId, string>>;
}

export const DEFAULT_EDITOR_SETTINGS: EditorSettings = {
  tabSize: 4,
  insertSpaces: true,
};

export const SETTINGS_TEMPLATE = `{
    // Palim settings (JSONC: comments and trailing commas allowed).
    // Workspace settings override user settings.
    "editor": {
        "tabSize": 4,
        "insertSpaces": true,
    },
    "keyBindings": [
        // { "command": "palette", "keys": "ctrl+k" },
    ],
}
`;

const ROOT_FIELDS = ["$schema", "editor", "keyBindings"] as const;
const EDITOR_FIELDS = ["tabSize", "insertSpaces"] as const;
const BINDING_FIELDS = ["command", "keys", "scope"] as const;
const SCOPES = ["global", "normal"] as const;

/* ---------------------------------------------------------------- */
/* Typo suggestions                                                  */
/* ---------------------------------------------------------------- */

function editDistance(a: string, b: string): number {
  const rows = a.length + 1;
  const cols = b.length + 1;
  let previous = Array.from({ length: cols }, (_, index) => index);
  for (let row = 1; row < rows; row += 1) {
    const current = [row];
    for (let col = 1; col < cols; col += 1) {
      current[col] = Math.min(
        (previous[col] ?? 0) + 1,
        (current[col - 1] ?? 0) + 1,
        (previous[col - 1] ?? 0) + (a[row - 1] === b[col - 1] ? 0 : 1),
      );
    }
    previous = current;
  }
  return previous[cols - 1] ?? 0;
}

/** The closest known spelling, when one is plausibly intended. */
export function suggest(value: string, known: readonly string[]): string | undefined {
  let best: string | undefined;
  let bestDistance = Number.POSITIVE_INFINITY;
  for (const candidate of known) {
    const distance = editDistance(value.toLowerCase(), candidate.toLowerCase());
    if (distance < bestDistance) {
      bestDistance = distance;
      best = candidate;
    }
  }
  const threshold = Math.max(1, Math.floor(value.length / 3));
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
  text: string,
  node: JsonNode,
  diagnostics: Diagnostic[],
): Partial<EditorSettings> {
  const editor: Partial<EditorSettings> = {};
  if (node.kind !== "object" || !node.properties) {
    diagnostics.push(
      makeDiagnostic(
        text,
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
            makeDiagnostic(
              text,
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
            makeDiagnostic(
              text,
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
          makeDiagnostic(
            text,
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

function validateKeyBindings(
  text: string,
  node: JsonNode,
  diagnostics: Diagnostic[],
): SettingsKeyBinding[] {
  const bindings: SettingsKeyBinding[] = [];
  if (node.kind !== "array" || !node.items) {
    diagnostics.push(
      makeDiagnostic(
        text,
        "error",
        `"keyBindings" must be an array, not ${kindName(node)}`,
        node.start,
        node.end,
      ),
    );
    return bindings;
  }
  const seenCommands = new Map<CommandId, JsonNode>();
  const seenKeys = new Map<string, CommandId>();
  for (const item of node.items) {
    if (item.kind !== "object" || !item.properties) {
      diagnostics.push(
        makeDiagnostic(
          text,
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
          makeDiagnostic(
            text,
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
        makeDiagnostic(
          text,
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
        makeDiagnostic(
          text,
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
        makeDiagnostic(
          text,
          "error",
          typoMessage("command", command, suggestion),
          commandNode.start,
          commandNode.end,
          suggestion,
        ),
      );
      continue;
    }
    if (keysNode.kind !== "string") {
      diagnostics.push(
        makeDiagnostic(
          text,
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
        makeDiagnostic(
          text,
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
          makeDiagnostic(
            text,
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
        makeDiagnostic(
          text,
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
    const conflictKey = `${effectiveScope}:${keys}`;
    const other = seenKeys.get(conflictKey);
    if (other && other !== id && keys !== "escape") {
      diagnostics.push(
        makeDiagnostic(
          text,
          "warning",
          `"${keys}" is also bound to "${other}" in ${effectiveScope} scope`,
          keysNode.start,
          keysNode.end,
        ),
      );
    }
    seenKeys.set(conflictKey, id);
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
 * and `validSyntax: false`.
 */
export function parseSettings(text: string): ParsedSettings {
  const { root, diagnostics } = parseJsonc(text);
  if (!root) {
    return {
      editor: {},
      keyBindings: [],
      diagnostics,
      validSyntax: diagnostics.length === 0,
    };
  }
  if (root.kind !== "object" || !root.properties) {
    diagnostics.push(
      makeDiagnostic(
        text,
        "error",
        `Settings must be an object, not ${kindName(root)}`,
        root.start,
        root.end,
      ),
    );
    return { editor: {}, keyBindings: [], diagnostics, validSyntax: true };
  }
  let editor: Partial<EditorSettings> = {};
  let keyBindings: SettingsKeyBinding[] = [];
  for (const property of root.properties) {
    switch (property.key) {
      case "$schema": {
        if (property.value.kind !== "string") {
          diagnostics.push(
            makeDiagnostic(
              text,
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
        editor = validateEditor(text, property.value, diagnostics);
        break;
      case "keyBindings":
        keyBindings = validateKeyBindings(text, property.value, diagnostics);
        break;
      default: {
        const suggestion = suggest(property.key, ROOT_FIELDS);
        diagnostics.push(
          makeDiagnostic(
            text,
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
  return { editor, keyBindings, diagnostics, validSyntax: true };
}

/* ---------------------------------------------------------------- */
/* Merging                                                           */
/* ---------------------------------------------------------------- */

/**
 * Merges layers in order over the defaults: later layers win.
 * The app passes user then workspace, so workspace overrides
 * user, and both override the built-in defaults. Key bindings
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
    for (const entry of layer.settings.keyBindings) {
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
    keyBindings: DEFAULT_BINDINGS.map(
      (binding) => byCommand.get(binding.command) ?? { ...binding },
    ),
    bindingSources,
  };
}

/* ---------------------------------------------------------------- */
/* Rewriting one value, preserving comments and formatting           */
/* ---------------------------------------------------------------- */

function indentOf(text: string): string {
  const match = /\n([ \t]+)"/.exec(text);
  return match?.[1] ?? "    ";
}

function lineIndentAt(text: string, offset: number): string {
  const lineStart = text.lastIndexOf("\n", offset - 1) + 1;
  const match = /^[ \t]*/.exec(text.slice(lineStart, offset));
  return match?.[0] ?? "";
}

function replaceRange(text: string, start: number, end: number, replacement: string): string {
  return text.slice(0, start) + replacement + text.slice(end);
}

/* Inserts `"key": value` into an object node, keeping existing
 * comments and the trailing-comma style of the file. */
function insertProperty(
  text: string,
  object: JsonNode,
  key: string,
  valueText: string,
): string {
  const indent = indentOf(text);
  const closingIndent = lineIndentAt(text, object.end - 1);
  const properties = object.properties ?? [];
  const entry = `${JSON.stringify(key)}: ${valueText}`;
  if (properties.length === 0) {
    const inner = text.slice(object.start + 1, object.end - 1);
    if (inner.includes("\n")) {
      return replaceRange(
        text,
        object.start + 1,
        object.end - 1,
        `\n${indent}${entry},\n${closingIndent}`,
      );
    }
    return replaceRange(text, object.start, object.end, `{ ${entry} }`);
  }
  const last = properties[properties.length - 1];
  if (!last) return text;
  const between = text.slice(last.value.end, object.end - 1);
  const propertyIndent = lineIndentAt(text, last.keyStart) || indent;
  if (between.includes(",")) {
    /* Trailing comma present: append after it, keep the style. */
    const commaAt = last.value.end + between.indexOf(",");
    return replaceRange(
      text,
      commaAt + 1,
      commaAt + 1,
      `\n${propertyIndent}${entry},`,
    );
  }
  return replaceRange(
    text,
    last.value.end,
    last.value.end,
    `,\n${propertyIndent}${entry}`,
  );
}

function setObjectProperty(
  text: string,
  object: JsonNode,
  key: string,
  valueText: string,
): string {
  const existing = findProperty(object, key);
  if (existing) {
    return replaceRange(text, existing.value.start, existing.value.end, valueText);
  }
  return insertProperty(text, object, key, valueText);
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

function bindingEntryText(entry: SettingsKeyBinding): string {
  const parts = [
    `"command": ${JSON.stringify(entry.command)}`,
    `"keys": ${JSON.stringify(entry.keys)}`,
  ];
  if (entry.scope !== undefined) parts.push(`"scope": ${JSON.stringify(entry.scope)}`);
  return `{ ${parts.join(", ")} }`;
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
    const indent = indentOf(text);
    return insertProperty(
      text,
      root,
      "keyBindings",
      `[\n${indent}${indent}${bindingEntryText(entry)},\n${indent}]`,
    );
  }
  const array = arrayProperty.value;
  if (array.kind !== "array" || !array.items) {
    throw new Error('"keyBindings" is not an array; fix the file before using the Settings UI.');
  }
  for (const item of array.items) {
    const command = findProperty(item, "command")?.value;
    if (command?.kind === "string" && command.value === entry.command) {
      let next = text;
      const keysProperty = findProperty(item, "keys");
      if (keysProperty) {
        next = replaceRange(
          next,
          keysProperty.value.start,
          keysProperty.value.end,
          JSON.stringify(entry.keys),
        );
      }
      if (entry.scope !== undefined) {
        /* Re-parse: offsets moved with the keys replacement. */
        const reparsed = parseForUpdate(next);
        const reparsedArray = findProperty(reparsed, "keyBindings")?.value;
        const reparsedItem = reparsedArray?.items?.find((candidate) => {
          const candidateCommand = findProperty(candidate, "command")?.value;
          return (
            candidateCommand?.kind === "string" &&
            candidateCommand.value === entry.command
          );
        });
        if (reparsedItem) {
          next = setObjectProperty(
            next,
            reparsedItem,
            "scope",
            JSON.stringify(entry.scope),
          );
        }
      }
      return next;
    }
  }
  const indent = indentOf(text);
  const items = array.items;
  if (items.length === 0) {
    const inner = text.slice(array.start + 1, array.end - 1);
    if (inner.includes("\n")) {
      return replaceRange(
        text,
        array.start + 1,
        array.end - 1,
        `\n${indent}${indent}${bindingEntryText(entry)},\n${indent}`,
      );
    }
    return replaceRange(
      text,
      array.start,
      array.end,
      `[${bindingEntryText(entry)}]`,
    );
  }
  const last = items[items.length - 1];
  if (!last) return text;
  const between = text.slice(last.end, array.end - 1);
  const itemIndent = lineIndentAt(text, last.start) || `${indent}${indent}`;
  if (between.includes(",")) {
    const commaAt = last.end + between.indexOf(",");
    return replaceRange(
      text,
      commaAt + 1,
      commaAt + 1,
      `\n${itemIndent}${bindingEntryText(entry)},`,
    );
  }
  return replaceRange(
    text,
    last.end,
    last.end,
    `,\n${itemIndent}${bindingEntryText(entry)}`,
  );
}

/** Clears every key binding override in settings text. */
export function clearKeyBindingsInText(text: string): string {
  const root = parseForUpdate(text);
  return setObjectProperty(text, root, "keyBindings", "[]");
}

/** Sets one `editor.*` value in settings text, preserving comments. */
export function setEditorSettingInText<K extends keyof EditorSettings>(
  text: string,
  key: K,
  value: EditorSettings[K],
): string {
  const root = parseForUpdate(text);
  const editorProperty = findProperty(root, "editor");
  if (!editorProperty) {
    const indent = indentOf(text);
    return insertProperty(
      text,
      root,
      "editor",
      `{\n${indent}${indent}${JSON.stringify(key)}: ${JSON.stringify(value)},\n${indent}}`,
    );
  }
  if (editorProperty.value.kind !== "object") {
    throw new Error('"editor" is not an object; fix the file before using the Settings UI.');
  }
  return setObjectProperty(
    text,
    editorProperty.value,
    key,
    JSON.stringify(value),
  );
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
    keyBindings: {
      type: "array",
      description:
        "Key binding overrides. Later entries win; unlisted commands keep their default keys.",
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
