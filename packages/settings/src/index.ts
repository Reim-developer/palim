/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Palim settings: JSONC documents, one per scope.
 *
 * User settings (~/.palim/settings.json) and workspace settings
 * (<workspace>/.palim/settings.json, overriding user) share one
 * schema with a `keyBindings` array. This package parses JSONC
 * with source ranges, validates against the schema with typo
 * suggestions, merges scopes over the defaults, and rewrites
 * single values for the Settings UI without dropping comments.
 */

export {
  MAX_DIAGNOSTICS,
  MAX_SETTINGS_DEPTH,
  diagnosticFactory,
  findProperty,
  makeDiagnostic,
  parseJsonc,
  positionAt,
} from "./jsonc";
export type {
  Diagnostic,
  DiagnosticFactory,
  DiagnosticSeverity,
  JsonKind,
  JsonNode,
  JsonProperty,
  JsoncParse,
} from "./jsonc";
export {
  DEFAULT_EDITOR_SETTINGS,
  DEFAULT_TERMINAL_SETTINGS,
  TERMINAL_LIMITS,
  SETTINGS_SCHEMA,
  SETTINGS_TEMPLATE,
  clearKeyBindingsInText,
  isSettingsPath,
  mergeSettings,
  parseSettings,
  setEditorSettingInText,
  setTerminalSettingInText,
  setKeyBindingInText,
  suggest,
} from "./settings";
export type {
  EditorSettings,
  EffectiveSettings,
  ParsedSettings,
  SettingsKeyBinding,
  SettingsLayer,
  SettingsScope,
  TerminalSettings,
} from "./settings";
