/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The backend contract shared by the Tauri core and the
 * in-memory preview, split by domain. Documents are
 * addressed by a stable numeric id in both: under Tauri the
 * Rust core owns every open document, its piece table,
 * journal, and undo history, and the UI renders a
 * virtualized window of lines fetched per frame; the preview
 * keeps the same documents in memory. Stats field names are
 * snake_case because that is the shape the Rust commands
 * return; the memory backend mirrors the shape. Durability
 * differs and is reported, never hidden: journaled, exists,
 * and recovery fields say what each backend can actually
 * promise. */

export * from "./types-document";
export * from "./types-lsp";
export * from "./types-git";
export * from "./types-database";
export * from "./types-review";
export * from "./types-plugin";
export * from "./types-backend";
