/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Tauri backend: every call crosses to the Rust core, which owns
 * the document. Uses the injected global bridge directly, so this
 * package needs no @tauri-apps/api dependency. Command names and
 * argument shapes match the Rust side exactly. */

import type {
  Backend,
  EncodingMode,
  Match,
  ReplaceResult,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
} from "./types";

interface TauriBridge {
  core: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  };
}

function bridge(): TauriBridge | undefined {
  if (typeof window === "undefined") return undefined;
  const candidate = (window as unknown as { __TAURI__?: TauriBridge })
    .__TAURI__;
  return candidate && candidate.core ? candidate : undefined;
}

export function hasTauri(): boolean {
  return bridge() !== undefined;
}

export interface TauriBackend extends Backend {
  kind: "tauri";
}

export function createTauriBackend(): TauriBackend {
  const invoke = <T>(
    command: string,
    args?: Record<string, unknown>,
  ): Promise<T> => {
    const tauri = bridge();
    if (tauri === undefined) {
      return Promise.reject(
        new Error(`Tauri bridge unavailable for command "${command}"`),
      );
    }
    return tauri.core.invoke<T>(command, args);
  };

  return {
    kind: "tauri",
    open: (path: string) => invoke<Stats>("open_document", { path }),
    getLines: (start: number, count: number) =>
      invoke<string[]>("get_lines", { start, count }),
    insert: (line: number, column: number, text: string) =>
      invoke<Stats>("insert_text", { line, column, text }),
    deleteRange: (
      startLine: number,
      startColumn: number,
      endLine: number,
      endColumn: number,
    ) =>
      invoke<Stats>("delete_range", {
        startLine,
        startColumn,
        endLine,
        endColumn,
      }),
    undo: () => invoke<Stats>("undo"),
    redo: () => invoke<Stats>("redo"),
    save: () => invoke<Stats>("save"),
    find: (query: string) => invoke<Match[]>("find", { query }),
    setEncoding: (encoding: string, mode: EncodingMode) =>
      invoke<Stats>("set_encoding", { encoding, mode }),
    setLineEnding: (lineEnding: string) =>
      invoke<Stats>("set_line_ending", { lineEnding }),
    replaceAll: (query: string, replacement: string) =>
      invoke<ReplaceResult>("replace_all", { query, replacement }),
    loadSettings: (workspaceHint?: string) =>
      invoke<SettingsFiles>("load_settings", {
        workspaceHint: workspaceHint ?? null,
      }),
    writeSettings: (scope: SettingsScope, text: string, workspaceHint?: string) =>
      invoke<SettingsFile>("write_settings", {
        scope,
        text,
        workspaceHint: workspaceHint ?? null,
      }),
    ensureSettings: (scope: SettingsScope, workspaceHint?: string) =>
      invoke<SettingsFile>("ensure_settings", {
        scope,
        workspaceHint: workspaceHint ?? null,
      }),
  };
}
