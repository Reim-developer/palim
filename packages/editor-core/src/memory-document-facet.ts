/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Document facet of the preview backend: opening, editing,
 * undo, saving, and encoding conversion over the document
 * store, the settings store, and the virtual tree. */

import {
  applyLineEnding,
  decodeBytes,
  detectLineEnding,
} from "./encoding";
import { MAX_IMAGE_BYTES, imageDataUrl } from "./image";
import { inspectImage } from "./image-info";
import { utf8Length, validateIndex } from "./memory-document";
import type {
  MemoryDocument,
  MemoryDocumentStore,
} from "./memory-document";
import { settingsScopeOf } from "./memory-settings";
import type { MemorySettingsStore } from "./memory-settings";
import { nameOf } from "./memory-tree";
import type { MemoryTree } from "./memory-tree";
import { ENCODINGS } from "./types";
import type {
  DocumentBackend,
  DocumentSummary,
  Encoding,
  EncodingMode,
  ImageData,
  ReplaceResult,
  Stats,
} from "./types";

type MemoryDocumentFacet = Pick<
  DocumentBackend,
  | "open"
  | "newDocument"
  | "activate"
  | "listDocuments"
  | "close"
  | "getLines"
  | "imageData"
  | "insert"
  | "deleteRange"
  | "undo"
  | "redo"
  | "save"
  | "saveAs"
  | "setEncoding"
  | "setLineEnding"
  | "replaceAll"
  | "reorderDocuments"
>;

export function createMemoryDocumentFacet(deps: {
  documents: MemoryDocumentStore;
  settings: MemorySettingsStore;
  tree: MemoryTree;
}): MemoryDocumentFacet {
  const { documents, settings, tree } = deps;
  const {
    docs,
    summaries,
    validatePosition,
    byId,
    assertText,
    stats,
    record,
    rawInsert,
    rawDelete,
    insertEnd,
    addDocument,
    addBytesDocument,
    encodeDocument,
  } = documents;

  const markSaved = (doc: MemoryDocument): void => {
    doc.savedBytes = encodeDocument(doc);
    doc.dirty = false;
    tree.registerVirtualFile(doc);
    settings.persistDocument(doc);
  };

  return {
    async open(path: string): Promise<Stats> {
      const existing = docs.find((entry) => entry.path === path);
      if (existing) return stats(existing);
      const scope = settingsScopeOf(path);
      if (scope) {
        return stats(
          addDocument(
            `settings.json (${scope === "user" ? "User" : "Workspace"})`,
            path,
            settings.text(scope) ?? "",
          ),
        );
      }
      const virtual = tree.file(path);
      if (!virtual) {
        throw new Error("The file could not be opened.");
      }
      const bytes = new Uint8Array(await virtual.arrayBuffer());
      return stats(
        addBytesDocument(nameOf(path), path, bytes),
      );
    },
    async newDocument(): Promise<Stats> {
      return stats(documents.createUntitled());
    },
    async activate(id: number): Promise<Stats> {
      return stats(byId(id));
    },
    async listDocuments(): Promise<DocumentSummary[]> {
      return summaries();
    },
    async close(id: number): Promise<DocumentSummary[]> {
      const index = docs.findIndex((entry) => entry.id === id);
      if (index !== -1) docs.splice(index, 1);
      return summaries();
    },
    /* Tab order is the document order; ids not open are
     * ignored, repeats do not duplicate a document, and
     * documents the caller did not name keep their order
     * after the named ones, as on the desktop. */
    async reorderDocuments(ids: number[]): Promise<DocumentSummary[]> {
      const named = new Set<number>();
      const ordered: MemoryDocument[] = [];
      for (const id of ids) {
        const doc = docs.find((entry) => entry.id === id);
        if (doc && !named.has(id)) {
          named.add(id);
          ordered.push(doc);
        }
      }
      for (const doc of docs) {
        if (!named.has(doc.id)) ordered.push(doc);
      }
      docs.splice(0, docs.length, ...ordered);
      return summaries();
    },
    async getLines(id: number, start: number, count: number): Promise<string[]> {
      validateIndex(start, "start");
      validateIndex(count, "count");
      return byId(id).lines.slice(start, start + count);
    },
    async imageData(id: number): Promise<ImageData> {
      const doc = byId(id);
      if (doc.kind !== "image" || doc.imageMime === null) {
        throw new Error(`${doc.name} is not an image document`);
      }
      if (doc.savedBytes.length > MAX_IMAGE_BYTES) {
        throw new Error(
          `${doc.name} is ${(doc.savedBytes.length / 1024 / 1024).toFixed(1)} MiB; images over ${MAX_IMAGE_BYTES / 1024 / 1024} MiB are too large to display`,
        );
      }
      return {
        mime: doc.imageMime,
        dataUrl: imageDataUrl(doc.imageMime, doc.savedBytes),
        bytes: doc.savedBytes.length,
        info: await inspectImage(doc.savedBytes, doc.imageMime),
      };
    },
    async insert(
      id: number,
      line: number,
      column: number,
      text: string,
    ): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      const at = validatePosition(doc, line, column);
      if (!text) return stats(doc);
      const end = insertEnd(at.line, at.column, text);
      record(doc, {
        undo: (target) =>
          rawDelete(target, at.line, at.column, end.line, end.column),
        redo: (target) => rawInsert(target, at.line, at.column, text),
      });
      rawInsert(doc, at.line, at.column, text);
      settings.persistDocument(doc);
      return stats(doc);
    },
    async deleteRange(
      id: number,
      startLine: number,
      startColumn: number,
      endLine: number,
      endColumn: number,
    ): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      const start = validatePosition(doc, startLine, startColumn);
      const end = validatePosition(doc, endLine, endColumn);
      /* An empty or reversed range deletes nothing, as in
       * the desktop core; it is never a duplicate. */
      if (
        end.line < start.line ||
        (end.line === start.line && end.column <= start.column)
      ) {
        return stats(doc);
      }
      const removed = rawDelete(
        doc,
        start.line,
        start.column,
        end.line,
        end.column,
      );
      record(doc, {
        undo: (target) => rawInsert(target, start.line, start.column, removed),
        redo: (target) =>
          rawDelete(target, start.line, start.column, end.line, end.column),
      });
      settings.persistDocument(doc);
      return stats(doc);
    },
    async undo(id: number): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      const entry = doc.undoStack.pop();
      if (entry) {
        entry.undo(doc);
        doc.redoStack.push(entry);
        doc.filter = null;
        doc.dirty = true;
        settings.persistDocument(doc);
      }
      return stats(doc);
    },
    async redo(id: number): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      const entry = doc.redoStack.pop();
      if (entry) {
        entry.redo(doc);
        doc.undoStack.push(entry);
        doc.filter = null;
        doc.dirty = true;
        settings.persistDocument(doc);
      }
      return stats(doc);
    },
    async save(id: number): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      if (doc.path === null) {
        throw new Error("document is untitled; save it under a path first");
      }
      markSaved(doc);
      return stats(doc);
    },
    async saveAs(id: number, rawPath: string): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      /* A bare name saved while a directory is open belongs to
       * that workspace, so the new file appears in its tree
       * instead of vanishing from Files. */
      const root = tree.workspaceRoot();
      const path =
        root &&
        !rawPath.startsWith(`${root}/`) &&
        !rawPath.includes("://") &&
        !settingsScopeOf(rawPath)
          ? `${root}/${rawPath.replace(/^\/+/, "")}`
          : rawPath;
      const owner = docs.find(
        (entry) => entry.id !== id && entry.path === path,
      );
      if (owner) {
        throw new Error(`${path} is already open in another tab`);
      }
      /* Encode before rebinding, so an unmappable character
       * fails without moving the document. */
      const savedBytes = encodeDocument(doc);
      doc.path = path;
      doc.name = nameOf(path);
      doc.savedBytes = savedBytes;
      doc.dirty = false;
      tree.registerVirtualFile(doc);
      settings.persistDocument(doc);
      return stats(doc);
    },
    async setEncoding(
      id: number,
      encoding: string,
      mode: EncodingMode,
    ): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      if (!(ENCODINGS as readonly string[]).includes(encoding)) {
        throw new Error(`unsupported encoding ${encoding}`);
      }
      const target = encoding as Encoding;
      if (mode === "reopen") {
        /* Reinterpret the bytes as last opened or saved,
         * discarding unsaved edits, as the desktop does. */
        const { text, decodeErrors } = decodeBytes(doc.savedBytes, target);
        doc.encoding = target;
        doc.detection = "chosen by user";
        doc.decodeErrors = decodeErrors;
        doc.lineEnding = detectLineEnding(text);
        const normalized = applyLineEnding(text, "LF");
        doc.lines = normalized.split("\n");
        doc.bytes = utf8Length(normalized);
        doc.filter = null;
        doc.undoStack = [];
        doc.redoStack = [];
        doc.dirty = false;
      } else if (target !== doc.encoding) {
        doc.encoding = target;
        doc.detection = "chosen by user";
        doc.dirty = true;
      }
      return stats(doc);
    },
    async setLineEnding(id: number, lineEnding: string): Promise<Stats> {
      const doc = byId(id);
      assertText(doc);
      if (lineEnding !== "LF" && lineEnding !== "CRLF") {
        throw new Error(`unsupported line ending ${lineEnding}`);
      }
      if (lineEnding !== doc.lineEnding) {
        doc.lineEnding = lineEnding;
        doc.dirty = true;
      }
      return stats(doc);
    },
    async replaceAll(
      id: number,
      query: string,
      replacement: string,
    ): Promise<ReplaceResult> {
      const doc = byId(id);
      assertText(doc);
      if (!query || query === replacement) {
        return { stats: stats(doc), replaced: 0 };
      }
      /* The desktop core replaces over the whole text, so a
       * query or replacement containing a newline behaves
       * the same here: matches may span lines and the result
       * is re-split into lines, never a newline embedded in
       * one line. One undo step restores the whole text. */
      const before = doc.lines.join("\n");
      const parts = before.split(query);
      const replaced = parts.length - 1;
      if (replaced > 0) {
        const after = parts.join(replacement);
        const apply = (target: MemoryDocument, text: string): void => {
          target.lines = text.split("\n");
          target.bytes = utf8Length(text);
        };
        record(doc, {
          undo: (target) => apply(target, before),
          redo: (target) => apply(target, after),
        });
        apply(doc, after);
        settings.persistDocument(doc);
      }
      return { stats: stats(doc), replaced };
    },
  };
}
