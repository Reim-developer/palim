/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Tauri backend: every call crosses to the Rust core, which owns
 * every open document. Uses the injected global bridge directly,
 * so this package needs no @tauri-apps/api dependency. Command
 * names and argument shapes match the Rust side exactly. The tab
 * summaries are cached here and updated from every result, so the
 * UI reads one list whichever backend is live. */

import type {
  Backend,
  DirectoryListing,
  DocumentSummary,
  EncodingMode,
  FilteredLine,
  FindResult,
  ImageData,
  LspCompletion,
  LspDiagnostic,
  LspHover,
  LspLocation,
  LspStatus,
  ReplaceResult,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
  TailPollResult,
} from "./types";
import { inspectImageBase64 } from "./image-info";

interface TauriBridge {
  core: {
    invoke<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  };
}

/** Directory listing as the Rust commands return it. */
interface DirectoryListingDto {
  path: string;
  name: string;
  entries: {
    name: string;
    path: string;
    is_directory: boolean;
    is_symlink: boolean;
  }[];
  truncated: boolean;
}

function normalizeListing(dto: DirectoryListingDto): DirectoryListing {
  return {
    path: dto.path,
    name: dto.name,
    entries: dto.entries.map((entry) => ({
      name: entry.name,
      path: entry.path,
      isDirectory: entry.is_directory,
      isSymlink: entry.is_symlink,
    })),
    truncated: dto.truncated,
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

  const docs: DocumentSummary[] = [];
  const upsert = (stats: Stats): Stats => {
    const summary: DocumentSummary = {
      id: stats.id,
      kind: stats.kind,
      name: stats.name,
      path: stats.path,
      dirty: stats.dirty,
    };
    const index = docs.findIndex((doc) => doc.id === stats.id);
    if (index === -1) docs.push(summary);
    else docs[index] = summary;
    return stats;
  };
  const tracked = async (pending: Promise<Stats>): Promise<Stats> =>
    upsert(await pending);

  const backend: TauriBackend = {
    kind: "tauri",
    docs,
    open: (path: string) => tracked(invoke<Stats>("open_document", { path })),
    newDocument: () => tracked(invoke<Stats>("new_document")),
    activate: (id: number) =>
      tracked(invoke<Stats>("activate_document", { id })),
    async listDocuments(): Promise<DocumentSummary[]> {
      const listed = await invoke<DocumentSummary[]>("list_documents");
      docs.splice(0, docs.length, ...listed);
      return docs;
    },
    async close(id: number, discard: boolean): Promise<DocumentSummary[]> {
      const listed = await invoke<DocumentSummary[]>("close_document", {
        id,
        discard,
      });
      docs.splice(0, docs.length, ...listed);
      return docs;
    },
    getLines: (id: number, start: number, count: number) =>
      invoke<string[]>("get_lines", { id, start, count }),
    async imageData(id: number): Promise<ImageData> {
      const raw = await invoke<{ mime: string; data_url: string; bytes: number }>(
        "get_image_data",
        { id },
      );
      /* Header inspection reads the payload already received
       * for the data URL, decoding only header offsets. */
      const payload = raw.data_url.slice(raw.data_url.indexOf(",") + 1);
      return {
        mime: raw.mime,
        dataUrl: raw.data_url,
        bytes: raw.bytes,
        info: await inspectImageBase64(payload, raw.mime),
      };
    },
    insert: (id: number, line: number, column: number, text: string) =>
      tracked(invoke<Stats>("insert_text", { id, line, column, text })),
    deleteRange: (
      id: number,
      startLine: number,
      startColumn: number,
      endLine: number,
      endColumn: number,
    ) =>
      tracked(
        invoke<Stats>("delete_range", {
          id,
          startLine,
          startColumn,
          endLine,
          endColumn,
        }),
      ),
    undo: (id: number) => tracked(invoke<Stats>("undo", { id })),
    redo: (id: number) => tracked(invoke<Stats>("redo", { id })),
    save: (id: number) => tracked(invoke<Stats>("save", { id })),
    saveAs: (id: number, path: string) =>
      tracked(invoke<Stats>("save_as", { id, path })),
    find: (id: number, query: string) =>
      invoke<FindResult>("find", { id, query }),
    setFilter: (id: number, query: string | null) =>
      invoke<{ total: number }>("set_filter", { id, query }),
    getFilteredLines: (id: number, startRow: number, count: number) =>
      invoke<FilteredLine[]>("get_filtered_lines", { id, startRow, count }),
    rowOfLine: (id: number, line: number) =>
      invoke<number | null>("row_of_line", { id, line }),
    async pollTail(id: number): Promise<TailPollResult> {
      const result = await invoke<{
        outcome: TailPollResult["outcome"];
        stats: Stats;
        appended_lines: number;
        filter_total: number | null;
      }>("poll_tail", { id });
      upsert(result.stats);
      return {
        outcome: result.outcome,
        stats: result.stats,
        appendedLines: result.appended_lines,
        filterTotal: result.filter_total,
      };
    },
    setEncoding: (id: number, encoding: string, mode: EncodingMode) =>
      tracked(invoke<Stats>("set_encoding", { id, encoding, mode })),
    setLineEnding: (id: number, lineEnding: string) =>
      tracked(invoke<Stats>("set_line_ending", { id, lineEnding })),
    async replaceAll(
      id: number,
      query: string,
      replacement: string,
    ): Promise<ReplaceResult> {
      const result = await invoke<ReplaceResult>("replace_all", {
        id,
        query,
        replacement,
      });
      upsert(result.stats);
      return result;
    },
    async pickOpenFile(): Promise<Stats | null> {
      const path = await invoke<string | null>("pick_open_file");
      return path === null ? null : backend.open(path);
    },
    pickSaveFile: (defaultName: string) =>
      invoke<string | null>("pick_save_file", { defaultName }),
    async workspace(): Promise<DirectoryListing | null> {
      return null;
    },
    async pickOpenDirectory(): Promise<DirectoryListing | null> {
      const path = await invoke<string | null>("pick_open_directory");
      return path === null ? null : backend.listDirectory(path);
    },
    async listDirectory(path: string): Promise<DirectoryListing> {
      return normalizeListing(
        await invoke<DirectoryListingDto>("list_directory", { path }),
      );
    },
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
    lspStatus: (id: number) => invoke<LspStatus>("lsp_status", { id }),
    async lspDiagnostics(id: number): Promise<LspDiagnostic[]> {
      const raw = await invoke<
        {
          line: number;
          column: number;
          end_line: number;
          end_column: number;
          severity: LspDiagnostic["severity"];
          message: string;
          source: string | null;
        }[]
      >("lsp_diagnostics", { id });
      return raw.map((diagnostic) => ({
        line: diagnostic.line,
        column: diagnostic.column,
        endLine: diagnostic.end_line,
        endColumn: diagnostic.end_column,
        severity: diagnostic.severity,
        message: diagnostic.message,
        source: diagnostic.source,
      }));
    },
    async lspCompletion(
      id: number,
      line: number,
      column: number,
    ): Promise<LspCompletion[]> {
      const raw = await invoke<
        {
          label: string;
          detail: string | null;
          kind: string | null;
          insert_text: string;
          range: {
            line: number;
            start_column: number;
            end_column: number;
          } | null;
        }[]
      >("lsp_completion", { id, line, column });
      return raw.map((item) => ({
        label: item.label,
        detail: item.detail,
        kind: item.kind,
        insertText: item.insert_text,
        range: item.range
          ? {
              line: item.range.line,
              startColumn: item.range.start_column,
              endColumn: item.range.end_column,
            }
          : null,
      }));
    },
    lspHover: (id: number, line: number, column: number) =>
      invoke<LspHover | null>("lsp_hover", { id, line, column }),
    lspDefinition: (id: number, line: number, column: number) =>
      invoke<LspLocation[]>("lsp_definition", { id, line, column }),
  };
  return backend;
}
