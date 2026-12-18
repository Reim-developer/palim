/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Settings storage for the preview backend and its settings
 * facet. The store owns the two settings texts; the facet is
 * the backend surface over it. */

import { SETTINGS_TEMPLATE } from "@palim/settings";

import { encodeText } from "./encoding";
import { utf8Length } from "./memory-document";
import type { MemoryDocument } from "./memory-document";
import type {
  SettingsBackend,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
} from "./types";

/* Settings in the preview live in browser storage, not on a
 * filesystem; their paths say so. A scope that was never written
 * does not exist yet, exactly like a missing settings file on
 * the desktop. */

export const USER_SETTINGS_PATH = "~/.palim/settings.json";
export const WORKSPACE_SETTINGS_PATH = ".palim/settings.json";

const WORKSPACE_SETTINGS_SEED = `{
    // Workspace settings: these override user settings
    // for this project only.
    "keyBindings": [],
}
`;

const SETTINGS_STORAGE_KEYS: Record<SettingsScope, string> = {
  user: "palim.settings.user.v1",
  workspace: "palim.settings.workspace.v1",
};

function storedSettings(scope: SettingsScope): string | null {
  try {
    return window.localStorage.getItem(SETTINGS_STORAGE_KEYS[scope]);
  } catch {
    return null;
  }
}

function storeSettings(scope: SettingsScope, text: string): void {
  try {
    window.localStorage.setItem(SETTINGS_STORAGE_KEYS[scope], text);
  } catch {
    /* Storage unavailable: settings still apply this session. */
  }
}

export function settingsScopeOf(path: string): SettingsScope | null {
  if (path === USER_SETTINGS_PATH) return "user";
  if (path === WORKSPACE_SETTINGS_PATH) return "workspace";
  return null;
}

/** The two settings texts and their persistence. */
export interface MemorySettingsStore {
  text(scope: SettingsScope): string | null;
  file(scope: SettingsScope): SettingsFile;
  applyText(scope: SettingsScope, text: string): void;
  persistDocument(doc: MemoryDocument): void;
  isOpen(scope: SettingsScope): boolean;
}

export function createMemorySettingsStore(
  docs: MemoryDocument[],
): MemorySettingsStore {
  const settingsText: Record<SettingsScope, string | null> = {
    user: storedSettings("user"),
    workspace: storedSettings("workspace"),
  };

  const path = (scope: SettingsScope): string =>
    scope === "user" ? USER_SETTINGS_PATH : WORKSPACE_SETTINGS_PATH;
  const file = (scope: SettingsScope): SettingsFile => ({
    scope,
    path: path(scope),
    text: settingsText[scope] ?? "",
    exists: settingsText[scope] !== null,
    recovered: false,
  });
  const applyText = (scope: SettingsScope, text: string): void => {
    settingsText[scope] = text;
    storeSettings(scope, text);
    const doc = docs.find((entry) => entry.path === path(scope));
    if (doc) {
      doc.lines = text.split("\n");
      doc.bytes = utf8Length(text);
      doc.filter = null;
      doc.savedBytes = encodeText(text, "UTF-8");
      doc.dirty = false;
    }
  };

  /* Unsaved settings edits persist like a journal: reloading
   * the preview reapplies them, as journal recovery does on the
   * desktop. Persisting happens on edit, not on stats reads. */
  const persistDocument = (doc: MemoryDocument): void => {
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
  };

  return {
    text: (scope) => settingsText[scope],
    file,
    applyText,
    persistDocument,
    isOpen: (scope) => docs.some((entry) => entry.path === path(scope)),
  };
}

export function createMemorySettingsFacet(
  store: MemorySettingsStore,
): SettingsBackend {
  return {
    async loadSettings(): Promise<SettingsFiles> {
      return {
        user: store.file("user"),
        workspace: store.file("workspace"),
      };
    },
    async writeSettings(
      scope: SettingsScope,
      text: string,
    ): Promise<SettingsFile> {
      if (store.isOpen(scope)) {
        throw new Error(
          "settings document is open; edit it in the editor",
        );
      }
      store.applyText(scope, text);
      return store.file(scope);
    },
    async ensureSettings(scope: SettingsScope): Promise<SettingsFile> {
      if (store.text(scope) === null) {
        store.applyText(
          scope,
          scope === "user" ? SETTINGS_TEMPLATE : WORKSPACE_SETTINGS_SEED,
        );
      }
      return store.file(scope);
    },
  };
}
