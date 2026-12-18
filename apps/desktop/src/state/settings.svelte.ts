/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import {
  COMMAND_IDS,
  TERMINAL_COMMANDS,
  normalizeKeys,
  validateKeys,
} from "@palim/keybindings";
import type { BindingScope, CommandId } from "@palim/keybindings";
import {
  SETTINGS_TEMPLATE,
  clearKeyBindingsInText,
  isSettingsPath,
  mergeSettings,
  parseSettings,
  setEditorSettingInText,
  setTerminalSettingInText,
  setKeyBindingInText,
} from "@palim/settings";
import type {
  Diagnostic,
  EditorSettings,
  EffectiveSettings,
  ParsedSettings,
  SettingsKeyBinding,
  SettingsScope,
  TerminalSettings,
} from "@palim/settings";
import { backend } from "@/lib/backend";
import { editor } from "@/state/editor.svelte";

/* Settings state: two JSONC documents, one effective result.
 *
 * User settings live in ~/.palim/settings.json, workspace
 * settings in <workspace>/.palim/settings.json, and workspace
 * overrides user, except terminal.shell, terminal.args, and
 * the terminal command bindings, which only user settings
 * may set. The Settings UI and the settings documents
 * themselves are two views of the same text: editing the JSON
 * applies live (valid entries apply even beside a typo, a syntax
 * error keeps the last valid layer), and changing a binding in
 * the UI rewrites the selected scope's document, preserving
 * comments. When that document is open in the editor, the write
 * goes through the editor journal; otherwise the backend
 * replaces the file atomically.
 *
 * Bindings saved by the previous localStorage-only Settings are
 * read as a legacy layer under user settings and folded into
 * ~/.palim/settings.json on the first user-scope write. */

export type { SettingsScope };

export interface SettingsScopeState {
  scope: SettingsScope;
  path: string;
  text: string;
  exists: boolean;
  recovered: boolean;
  parsed: ParsedSettings;
  diagnostics: Diagnostic[];
}

const LEGACY_STORAGE_KEY = "palim.keybindings.v1";

function emptyParsed(): ParsedSettings {
  return { editor: {}, terminal: {}, keyBindings: [], diagnostics: [], validSyntax: true };
}

function scopeState(
  scope: SettingsScope,
  path: string,
  text: string,
  exists: boolean,
  recovered = false,
): SettingsScopeState {
  /* Parsing runs in a document-change listener: it must never
   * throw back into the editor, whatever the text contains. */
  let parsed: ParsedSettings;
  try {
    parsed = parseSettings(text, scope);
  } catch {
    parsed = {
      ...emptyParsed(),
      validSyntax: false,
      diagnostics: [
        {
          severity: "error",
          message: "Settings could not be parsed",
          start: 0,
          end: 1,
          line: 0,
          column: 0,
          endLine: 0,
          endColumn: 1,
        },
      ],
    };
  }
  return {
    scope,
    path,
    text,
    exists,
    recovered,
    parsed,
    diagnostics: parsed.diagnostics,
  };
}

function legacyLayer(): ParsedSettings {
  const parsed = emptyParsed();
  try {
    const raw = window.localStorage.getItem(LEGACY_STORAGE_KEY);
    if (!raw) return parsed;
    const saved = JSON.parse(raw) as unknown;
    const entries: [string, unknown][] = Array.isArray(saved)
      ? saved.flatMap((entry) =>
          entry && typeof entry === "object"
            ? [
                [
                  String((entry as { command?: unknown }).command ?? ""),
                  (entry as { keys?: unknown }).keys,
                ] as [string, unknown],
              ]
            : [],
        )
      : saved && typeof saved === "object"
        ? Object.entries(saved as Record<string, unknown>)
        : [];
    for (const [command, value] of entries) {
      const keys =
        typeof value === "string"
          ? value
          : value && typeof value === "object"
            ? (value as { keys?: unknown }).keys
            : undefined;
      if (
        typeof keys === "string" &&
        (COMMAND_IDS as readonly string[]).includes(command) &&
        validateKeys(keys) === null
      ) {
        parsed.keyBindings.push({
          command: command as CommandId,
          keys: normalizeKeys(keys),
        });
      }
    }
  } catch {
    /* Unreadable legacy storage: defaults apply. */
  }
  return parsed;
}

export class SettingsStore {
  selectedScope = $state<SettingsScope>("user");
  user = $state<SettingsScopeState>(
    scopeState("user", "", "", false),
  );
  workspace = $state<SettingsScopeState>(
    scopeState("workspace", "", "", false),
  );
  loaded = $state(false);
  error = $state("");

  #legacy = $state<ParsedSettings>(legacyLayer());
  #lastGood: Record<SettingsScope, ParsedSettings> = {
    user: emptyParsed(),
    workspace: emptyParsed(),
  };
  #workspaceHint: string | undefined = undefined;
  /** Root of the directory the user opened, when they opened
   * one. Workspace settings stay bound to it even when a file
   * outside the directory is opened afterwards. */
  #workspaceRoot: string | undefined = undefined;
  #queue: Promise<void> = Promise.resolve();

  effective: EffectiveSettings = $derived(
    mergeSettings([
      { source: "legacy", settings: this.#legacy },
      { source: "user", settings: this.#effectiveLayer("user") },
      { source: "workspace", settings: this.#effectiveLayer("workspace") },
    ]),
  );

  constructor() {
    editor.addDocumentListener((path, text) => {
      this.#onDocumentChanged(path, text);
    });
    editor.addWorkspaceListener((root) => {
      this.#workspaceRoot = root;
      void this.load(`${root}/.palim/settings.json`);
    });
  }

  /* A syntax error keeps the last valid layer effective, so
   * bindings do not vanish mid-keystroke; schema errors apply
   * their valid siblings immediately. */
  #effectiveLayer(scope: SettingsScope): ParsedSettings {
    const state = scope === "user" ? this.user : this.workspace;
    return state.parsed.validSyntax ? state.parsed : this.#lastGood[scope];
  }

  stateFor(scope: SettingsScope): SettingsScopeState {
    return scope === "user" ? this.user : this.workspace;
  }

  get selected(): SettingsScopeState {
    return this.stateFor(this.selectedScope);
  }

  async load(workspaceHint?: string): Promise<void> {
    if (workspaceHint) this.#workspaceHint = workspaceHint;
    try {
      const files = await backend.loadSettings(this.#workspaceHint);
      this.#adopt(
        "user",
        files.user.path,
        files.user.text,
        files.user.exists,
        files.user.recovered,
      );
      this.#adopt(
        "workspace",
        files.workspace.path,
        files.workspace.text,
        files.workspace.exists,
        files.workspace.recovered,
      );
      this.loaded = true;
      this.error = "";
      this.#syncEditorDiagnostics();
    } catch (error) {
      this.error = String(error);
    }
  }

  #adopt(
    scope: SettingsScope,
    path: string,
    text: string,
    exists: boolean,
    recovered = false,
  ): void {
    const state = scopeState(scope, path, text, exists, recovered);
    if (scope === "user") this.user = state;
    else this.workspace = state;
    if (state.parsed.validSyntax) this.#lastGood[scope] = state.parsed;
  }

  #syncEditorDiagnostics(): void {
    const path = editor.stats?.path;
    if (!path || !isSettingsPath(path)) {
      editor.diagnostics = [];
      return;
    }
    const scope = this.#scopeForPath(path);
    editor.diagnostics = scope ? this.stateFor(scope).diagnostics : [];
  }

  #scopeForPath(path: string): SettingsScope | null {
    if (path === this.user.path) return "user";
    if (path === this.workspace.path) return "workspace";
    if (!isSettingsPath(path)) return null;
    /* A settings document opened by a different spelling of its
     * path: the user file is the one under the home .palim. */
    return path.replace(/\\/g, "/").includes("/.palim/settings.json") &&
      this.workspace.path.replace(/\\/g, "/") !== path.replace(/\\/g, "/") &&
      path.startsWith("~")
      ? "user"
      : "workspace";
  }

  #onDocumentChanged(path: string, text: string | null): void {
    if (isSettingsPath(path) && text !== null) {
      const scope = this.#scopeForPath(path) ?? "workspace";
      this.#adopt(scope, path, text, true);
      editor.diagnostics = this.stateFor(scope).diagnostics;
      return;
    }
    editor.diagnostics = [];
    /* A document from another workspace re-resolves workspace
     * settings; a document inside the current workspace does
     * not, so unsaved settings edits stay effective. */
    const workspaceRoot = this.workspace.path.replace(
      /[\\/]\.palim[\\/]settings\.json$/,
      "",
    );
    if (
      this.loaded &&
      !this.#workspaceRoot &&
      workspaceRoot &&
      !path.startsWith(workspaceRoot) &&
      path !== this.#workspaceHint
    ) {
      void this.load(path);
    } else if (!this.#workspaceHint) {
      this.#workspaceHint = path;
    }
  }

  #enqueue(operation: () => Promise<void>): Promise<boolean> {
    let ok = true;
    const run = async (): Promise<void> => {
      try {
        await operation();
        this.error = "";
      } catch (error) {
        ok = false;
        this.error = String(error instanceof Error ? error.message : error);
      }
    };
    this.#queue = this.#queue.then(run, run);
    return this.#queue.then(() => ok);
  }

  /* Writes transformed text to one scope. Open documents go
   * through the editor (journal, then save); closed documents
   * are replaced atomically by the backend. */
  async #writeScope(
    scope: SettingsScope,
    transform: (text: string) => string,
  ): Promise<void> {
    const state = this.stateFor(scope);
    const base = state.text.trim() ? state.text : SETTINGS_TEMPLATE;
    const text = transform(base);
    const open = editor.docs.find((doc) => doc.path === state.path);
    if (open) {
      await editor.replaceWholeText(text, open.id);
      await editor.saveDocument(open.id);
      return;
    }
    const written = await backend.writeSettings(
      scope,
      text,
      this.#workspaceHint,
    );
    this.#adopt(
      scope,
      written.path,
      written.text,
      written.exists,
      written.recovered,
    );
  }

  /** Sets one binding in the selected scope. */
  updateKeyBinding(
    command: CommandId,
    keys: string,
    scope: BindingScope,
  ): Promise<boolean> {
    const target = this.selectedScope;
    if (target === "workspace" && TERMINAL_COMMANDS.has(command)) {
      /* The panel disables these rows in Workspace scope; this
       * guard keeps the rule if a caller bypasses the panel. */
      editor.notify("Terminal keys can only be changed in User settings");
      return Promise.resolve(false);
    }
    return this.#enqueue(async () => {
      await this.#writeScope(target, (text) => {
        let next = text;
        if (target === "user") {
          /* Fold legacy overrides into the user document first,
           * so clearing localStorage loses nothing. */
          for (const entry of this.#legacy.keyBindings) {
            if (entry.command !== command) {
              next = setKeyBindingInText(next, entry);
            }
          }
        }
        return setKeyBindingInText(next, { command, keys, scope });
      });
      if (target === "user") this.#clearLegacy();
    });
  }

  /** Clears binding overrides in the selected scope. */
  resetKeyBindings(): Promise<boolean> {
    const target = this.selectedScope;
    return this.#enqueue(async () => {
      await this.#writeScope(target, (text) => clearKeyBindingsInText(text));
      if (target === "user") this.#clearLegacy();
    });
  }

  setTerminalSetting<K extends keyof TerminalSettings>(
    key: K,
    value: TerminalSettings[K],
  ): Promise<boolean> {
    const target = this.selectedScope;
    return this.#enqueue(async () => {
      if (target === "workspace" && (key === "shell" || key === "args")) {
        throw new Error(
          `"terminal.${key}" can only be set in user settings`,
        );
      }
      await this.#writeScope(target, (text) =>
        setTerminalSettingInText(text, key, value),
      );
    });
  }

  setEditorSetting<K extends keyof EditorSettings>(
    key: K,
    value: EditorSettings[K],
  ): Promise<boolean> {
    const target = this.selectedScope;
    return this.#enqueue(() =>
      this.#writeScope(target, (text) => setEditorSettingInText(text, key, value)),
    );
  }

  #clearLegacy(): void {
    this.#legacy = emptyParsed();
    try {
      window.localStorage.removeItem(LEGACY_STORAGE_KEY);
    } catch {
      /* Storage unavailable: the layer is already cleared. */
    }
  }

  /** Opens one scope's settings.json in the editor, creating the
   * template first when the file does not exist. */
  async openSettings(scope: SettingsScope): Promise<void> {
    this.selectedScope = scope;
    const state = this.stateFor(scope);
    const open = editor.docs.find((doc) => doc.path === state.path);
    if (open) {
      await editor.activateTab(open.id);
      return;
    }
    try {
      const file = await backend.ensureSettings(scope, this.#workspaceHint);
      this.#adopt(scope, file.path, file.text, file.exists, file.recovered);
      await editor.openPath(file.path);
    } catch (error) {
      this.error = String(error instanceof Error ? error.message : error);
    }
  }

  /** Binding entries written in one scope, for provenance. */
  entriesFor(scope: SettingsScope): SettingsKeyBinding[] {
    return this.#effectiveLayer(scope).keyBindings;
  }
}

export const settings = new SettingsStore();
