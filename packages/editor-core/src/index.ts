/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Editor core: the backend contract, both backends, and the
 * display tokenizer, extracted from the vanilla frontend so the
 * Svelte app consumes them as a package. */

import { createMemoryBackend } from "./memory";
import { createTauriBackend, hasTauri } from "./tauri";
import type { Backend } from "./types";

export { ENCODINGS, FIND_LIMIT } from "./types";
export type {
  Backend,
  DocumentSummary,
  Encoding,
  EncodingMode,
  FindMatch,
  LineEnding,
  Match,
  ReplaceResult,
  SampleDoc,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
} from "./types";
export { SAMPLE_DOCS, createMemoryBackend } from "./memory";
export type { MemoryBackend, MemoryDocument } from "./memory";
export { createTauriBackend, hasTauri } from "./tauri";
export type { TauriBackend } from "./tauri";
export { KEYWORDS, tokenize } from "./tokenize";
export type { Token, TokenClass, TokenizeLanguage } from "./tokenize";

/** The real core under Tauri, the seeded preview anywhere else. */
export function createBackend(): Backend {
  return hasTauri() ? createTauriBackend() : createMemoryBackend();
}
