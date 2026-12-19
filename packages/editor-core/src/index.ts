/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Editor core: the backend contract, both backends, and the
 * display tokenizer. */

import { createMemoryBackend } from "./memory";
import { createTauriBackend, hasTauri } from "./tauri";
import type { Backend } from "./types";

export { ENCODINGS, FIND_LIMIT, FOLDER_SEARCH_LIMIT } from "./types";
export type {
  Backend,
  DatabaseBackend,
  DocumentBackend,
  GitBackend,
  LspBackend,
  PluginBackend,
  PreviewBackend,
  ReviewBackend,
  SettingsBackend,
  WorkspaceBackend,
  DirectoryEntry,
  DirectoryListing,
  DocumentKind,
  DocumentSummary,
  DbCell,
  DbPage,
  DbParam,
  DbSchema,
  DbSchemaObject,
  DbSummary,
  Encoding,
  EncodingMode,
  FindMatch,
  FilteredLine,
  FindResult,
  FolderMatch,
  FolderSearchOptions,
  FolderSearchResult,
  GitChangeKind,
  GitCommitResult,
  GitDiff,
  GitDiffLine,
  GitEntry,
  GitStatus,
  ImageData,
  ImportResult,
  LineEnding,
  LspApplySummary,
  LspCodeAction,
  LspCommand,
  LspCompletion,
  LspDiagnostic,
  LspFileEdits,
  LspHover,
  LspLocation,
  LspParameter,
  LspPrepareRename,
  LspSignature,
  LspSignatureHelp,
  LspStatus,
  LspTextEdit,
  LspWorkspaceEdit,
  Match,
  ReplaceResult,
  SeedDoc,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  AgentApplied,
  AgentEditInput,
  AgentEditPreview,
  AgentProposal,
  AgentProposalInput,
  DbWriteOutcome,
  GitBranch,
  GitBranches,
  GitCredentials,
  GitRemote,
  GitStashEntry,
  GitTransfer,
  MergeResolution,
  MergeSegment,
  MergeSession,
  PgConfigInput,
  ImageEditOperation,
  ImageEditResult,
  ImageEditSaved,
  PluginCallResult,
  PluginManifestInfo,
  PluginSummary,
  PluginTextResult,
  PluginValue,
  ReviewList,
  Stats,
  TailPollResult,
} from "./types";
export { DocumentRegistry } from "./document-registry";
export { createMemoryBackend } from "./memory";
export type { MemoryBackend, MemoryDocument } from "./memory";
export { createTauriBackend, hasTauri, onNativeFileDrop } from "./tauri";
export type { TauriBackend } from "./tauri";
export type { DetectedEncoding, Detection } from "./encoding";
export {
  applyLineEnding,
  decodeBytes,
  detectEncoding,
  detectEncodingInfo,
  detectLineEnding,
  encodeText,
} from "./encoding";
export { KEYWORDS, tokenize } from "./tokenize";
export { MAX_IMAGE_BYTES, imageDataUrl, imageMimeForName } from "./image";
export { inspectImage, inspectImageBase64 } from "./image-info";
export type { ImageInfo, ImageInfoRow, ImageInfoSection } from "./image-info";
export type { Token, TokenClass, TokenizeLanguage } from "./tokenize";

/** The real core under Tauri, the in-memory preview anywhere else. */
export function createBackend(): Backend {
  return hasTauri() ? createTauriBackend() : createMemoryBackend();
}
