/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Language-server shapes. */

export interface LspStatus {
  state: "ready" | "starting" | "unavailable" | "unsupported";
  server: string | null;
  language: string | null;
  message: string;
}

/** One published diagnostic, in editor columns. */
export interface LspDiagnostic {
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  severity: "error" | "warning" | "info";
  message: string;
  source: string | null;
}

/** One completion candidate. `range` is the span the insert
 * text replaces when the server gave a text edit. */
export interface LspCompletion {
  label: string;
  detail: string | null;
  kind: string | null;
  insertText: string;
  range: { line: number; startColumn: number; endColumn: number } | null;
}

export interface LspHover {
  /** Markdown as the server sent it. */
  text: string;
}

export interface LspLocation {
  path: string;
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  /** The target line, trimmed, for list display. */
  preview: string | null;
}

/** The span a rename would replace, in editor columns. */
export interface LspPrepareRename {
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  placeholder: string | null;
}

/** One replacement in a workspace edit. Columns are UTF-16
 * code units as the server sent them: the edit is opaque
 * here and converted against each target document's current
 * text when the backend applies it. */
export interface LspTextEdit {
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  newText: string;
}

export interface LspFileEdits {
  path: string;
  edits: LspTextEdit[];
  /** Document version the edits were computed against, or
   * null when the server made no claim. Opaque here; the
   * backend refuses a stale version at apply time. */
  expectedVersion: number | null;
}

/** A rename or code-action edit across files. Apply it
 * through `lspApplyEdit`; do not interpret the ranges. */
export interface LspWorkspaceEdit {
  files: LspFileEdits[];
}

/** A server command attached to a code action. `arguments`
 * is opaque JSON handed back to the server unchanged. */
export interface LspCommand {
  title: string;
  command: string;
  arguments: unknown;
}

export interface LspCodeAction {
  title: string;
  kind: string | null;
  isPreferred: boolean;
  edit: LspWorkspaceEdit | null;
  command: LspCommand | null;
  /** Opaque payload for resolving the edit on demand. */
  data: unknown;
  /** Why the action cannot run, when it cannot. */
  disabledReason: string | null;
}

export interface LspParameter {
  label: string;
  /** Character offsets into the signature label. */
  start: number | null;
  end: number | null;
  documentation: string | null;
}

export interface LspSignature {
  label: string;
  documentation: string | null;
  parameters: LspParameter[];
}

export interface LspSignatureHelp {
  signatures: LspSignature[];
  activeSignature: number;
  activeParameter: number | null;
}

/** What applying a workspace edit did. Open files stay
 * dirty; `savedFiles` were written to disk. */
export interface LspApplySummary {
  files: number;
  edits: number;
  savedFiles: number;
}


/** How one file changed, on either side of the index. */
