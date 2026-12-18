/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* In-memory backend for the browser preview. Same interface and
 * stats shape as the Tauri commands, documents addressed by id in
 * both. It starts empty, like the desktop: no seeded documents
 * and no workspace until the user opens one. Picked files are
 * decoded with the same detection the Rust core uses, encoding
 * conversion and reopen act on the real bytes, and saving
 * encodes with the chosen encoding and line ending, failing on
 * unmappable characters. Only durability differs, and the
 * status bar says so. */

import { createDesktopOnlyFacets } from "./memory-desktop";
import { createMemoryDocumentStore } from "./memory-document";
import type { MemoryDocument } from "./memory-document";
import { createMemoryDocumentFacet } from "./memory-document-facet";
import { createMemoryQueryFacet } from "./memory-query";
import {
  createMemorySettingsFacet,
  createMemorySettingsStore,
} from "./memory-settings";
import { createMemoryTree } from "./memory-tree";
import { createMemoryUnavailableFacet } from "./memory-unavailable";
import { createMemoryWorkspaceFacet } from "./memory-workspace";
import type { Backend, SeedDoc } from "./types";

export {
  USER_SETTINGS_PATH,
  WORKSPACE_SETTINGS_PATH,
} from "./memory-settings";
export type { MemoryDocument, UndoEntry } from "./memory-document";

export interface MemoryBackend extends Backend {
  kind: "memory";
  docs: MemoryDocument[];
}

export function createMemoryBackend(
  seedDocs: readonly SeedDoc[] = [],
): MemoryBackend {
  const documents = createMemoryDocumentStore(seedDocs);
  const settings = createMemorySettingsStore(documents.docs);
  const tree = createMemoryTree(documents.docs);
  const backend: MemoryBackend = {
    kind: "memory",
    docs: documents.docs,
    ...createMemoryDocumentFacet({ documents, settings, tree }),
    ...createMemoryQueryFacet({ documents, tree }),
    ...createMemoryWorkspaceFacet({ documents, tree }),
    ...createMemorySettingsFacet(settings),
    ...createMemoryUnavailableFacet(),
    ...createDesktopOnlyFacets(),
  };
  return backend;
}
