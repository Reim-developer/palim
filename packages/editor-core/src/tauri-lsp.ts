/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Language-server commands over Tauri IPC. Rust DTOs are
 * snake_case, normalized here once. Workspace edits stay
 * opaque: the backend converts their ranges at apply time. */

import type {
  Backend,
  LspApplySummary,
  LspCodeAction,
  LspCommand,
  LspCompletion,
  LspDiagnostic,
  LspLocation,
  LspPrepareRename,
  LspSignatureHelp,
  LspWorkspaceEdit,
} from "./types";

export type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

interface LocationDto {
  path: string;
  line: number;
  column: number;
  end_line: number;
  end_column: number;
  preview: string | null;
}

function normalizeLocation(dto: LocationDto): LspLocation {
  return {
    path: dto.path,
    line: dto.line,
    column: dto.column,
    endLine: dto.end_line,
    endColumn: dto.end_column,
    preview: dto.preview,
  };
}

interface WorkspaceEditDto {
  files: {
    path: string;
    expected_version: number | null;
    edits: {
      line: number;
      column: number;
      end_line: number;
      end_column: number;
      new_text: string;
    }[];
  }[];
}

function normalizeEdit(dto: WorkspaceEditDto): LspWorkspaceEdit {
  return {
    files: dto.files.map((file) => ({
      path: file.path,
      expectedVersion: file.expected_version ?? null,
      edits: file.edits.map((edit) => ({
        line: edit.line,
        column: edit.column,
        endLine: edit.end_line,
        endColumn: edit.end_column,
        newText: edit.new_text,
      })),
    })),
  };
}

function editDto(edit: LspWorkspaceEdit): WorkspaceEditDto {
  return {
    files: edit.files.map((file) => ({
      path: file.path,
      expected_version: file.expectedVersion,
      edits: file.edits.map((textEdit) => ({
        line: textEdit.line,
        column: textEdit.column,
        end_line: textEdit.endLine,
        end_column: textEdit.endColumn,
        new_text: textEdit.newText,
      })),
    })),
  };
}

interface CodeActionDto {
  title: string;
  kind: string | null;
  is_preferred: boolean;
  edit: WorkspaceEditDto | null;
  command: LspCommand | null;
  data: unknown;
  disabled_reason: string | null;
}

function normalizeAction(dto: CodeActionDto): LspCodeAction {
  return {
    title: dto.title,
    kind: dto.kind,
    isPreferred: dto.is_preferred,
    edit: dto.edit ? normalizeEdit(dto.edit) : null,
    command: dto.command,
    data: dto.data,
    disabledReason: dto.disabled_reason,
  };
}

function actionDto(action: LspCodeAction): CodeActionDto {
  return {
    title: action.title,
    kind: action.kind,
    is_preferred: action.isPreferred,
    edit: action.edit ? editDto(action.edit) : null,
    command: action.command,
    data: action.data,
    disabled_reason: action.disabledReason,
  };
}

interface SummaryDto {
  files: number;
  edits: number;
  saved_files: number;
}

function normalizeSummary(dto: SummaryDto): LspApplySummary {
  return { files: dto.files, edits: dto.edits, savedFiles: dto.saved_files };
}

type LspBackend = Pick<
  Backend,
  | "lspStatus"
  | "lspDiagnostics"
  | "lspCompletion"
  | "lspHover"
  | "lspDefinition"
  | "lspPrepareRename"
  | "lspRename"
  | "lspReferences"
  | "lspCodeActions"
  | "lspResolveCodeAction"
  | "lspExecuteCommand"
  | "lspApplyEdit"
  | "lspSignatureHelp"
>;

export function createLspBackend(invoke: Invoke): LspBackend {
  return {
    lspStatus: (id) => invoke("lsp_status", { id }),
    async lspDiagnostics(id): Promise<LspDiagnostic[]> {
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
    async lspCompletion(id, line, column): Promise<LspCompletion[]> {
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
    lspHover: (id, line, column) => invoke("lsp_hover", { id, line, column }),
    async lspDefinition(id, line, column): Promise<LspLocation[]> {
      const raw = await invoke<LocationDto[]>("lsp_definition", { id, line, column });
      return raw.map(normalizeLocation);
    },
    async lspPrepareRename(id, line, column) {
      const raw = await invoke<{
        line: number;
        column: number;
        end_line: number;
        end_column: number;
        placeholder: string | null;
      } | null>("lsp_prepare_rename", { id, line, column });
      if (!raw) return null;
      const prepared: LspPrepareRename = {
        line: raw.line,
        column: raw.column,
        endLine: raw.end_line,
        endColumn: raw.end_column,
        placeholder: raw.placeholder,
      };
      return prepared;
    },
    async lspRename(id, line, column, newName) {
      return normalizeEdit(
        await invoke<WorkspaceEditDto>("lsp_rename", { id, line, column, newName }),
      );
    },
    async lspReferences(id, line, column): Promise<LspLocation[]> {
      const raw = await invoke<LocationDto[]>("lsp_references", { id, line, column });
      return raw.map(normalizeLocation);
    },
    async lspCodeActions(
      id,
      startLine,
      startColumn,
      endLine,
      endColumn,
    ): Promise<LspCodeAction[]> {
      const raw = await invoke<CodeActionDto[]>("lsp_code_actions", {
        id, startLine, startColumn, endLine, endColumn,
      });
      return raw.map(normalizeAction);
    },
    async lspResolveCodeAction(id, action) {
      return normalizeAction(
        await invoke<CodeActionDto>("lsp_resolve_code_action", {
          id,
          action: actionDto(action),
        }),
      );
    },
    async lspExecuteCommand(id, command, workspaceRoot) {
      return normalizeSummary(
        await invoke<SummaryDto>("lsp_execute_command", {
          id,
          command,
          workspaceRoot,
        }),
      );
    },
    async lspApplyEdit(edit, workspaceRoot) {
      return normalizeSummary(
        await invoke<SummaryDto>("lsp_apply_edit", {
          edit: editDto(edit),
          workspaceRoot,
        }),
      );
    },
    async lspSignatureHelp(id, line, column) {
      const raw = await invoke<{
        signatures: {
          label: string;
          documentation: string | null;
          parameters: {
            label: string;
            start: number | null;
            end: number | null;
            documentation: string | null;
          }[];
        }[];
        active_signature: number;
        active_parameter: number | null;
      } | null>("lsp_signature_help", { id, line, column });
      if (!raw) return null;
      const help: LspSignatureHelp = {
        signatures: raw.signatures,
        activeSignature: raw.active_signature,
        activeParameter: raw.active_parameter,
      };
      return help;
    },
  };
}
