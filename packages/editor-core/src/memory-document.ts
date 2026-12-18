/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Open documents of the preview backend: the document store,
 * undo recording, raw line edits, and encoding on save.
 * Documents are addressed by id, as in the desktop core. */

import {
  applyLineEnding,
  decodeBytes,
  detectEncodingInfo,
  detectLineEnding,
  encodeText,
} from "./encoding";
import type { Detection } from "./encoding";
import { imageMimeForName } from "./image";
import type {
  DocumentSummary,
  Encoding,
  LineEnding,
  SeedDoc,
  Stats,
} from "./types";

/** One undoable edit as inverse operations. Storing whole
 * line-array snapshots cost O(lines) pointers per keystroke;
 * an entry here holds only the text it inserted or removed. */
export interface UndoEntry {
  undo: (doc: MemoryDocument) => void;
  redo: (doc: MemoryDocument) => void;
}

/** One open document in the preview, with its own undo history. */
export interface MemoryDocument extends DocumentSummary {
  /** MIME type for image documents, null for text. */
  imageMime: string | null;
  lines: string[];
  /** UTF-8 byte length of the LF-joined text, maintained
   * incrementally so stats never re-encodes the document. */
  bytes: number;
  undoStack: UndoEntry[];
  redoStack: UndoEntry[];
  encoding: Encoding;
  detection: Detection;
  decodeErrors: boolean;
  lineEnding: LineEnding;
  /** Bytes as last opened or saved; reopen reinterprets these. */
  savedBytes: Uint8Array;
  /** Cached filter index: query plus matching line numbers. */
  filter: { query: string; lines: Uint32Array } | null;
}

interface DocumentInit {
  imageMime?: string;
  encoding?: Encoding;
  detection?: Detection;
  decodeErrors?: boolean;
  lineEnding?: LineEnding;
  savedBytes?: Uint8Array;
}

/** UTF-8 byte length without encoding into a new buffer. */
export function utf8Length(text: string): number {
  let bytes = 0;
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return bytes;
}

/** A line, column, or count from a caller: the desktop core
 * takes unsigned integers, so anything else (negative,
 * fractional, NaN, infinite) is rejected instead of being
 * folded into slice arithmetic that corrupts the document. */
export function validateIndex(value: number, name: string): number {
  if (!Number.isInteger(value) || value < 0) {
    throw new Error(`${name} must be a non-negative integer`);
  }
  return value;
}

/** The open documents and the operations every facet shares. */
export interface MemoryDocumentStore {
  docs: MemoryDocument[];
  summaries(): DocumentSummary[];
  validatePosition(
    doc: MemoryDocument,
    line: number,
    column: number,
  ): { line: number; column: number };
  byId(id: number): MemoryDocument;
  assertText(doc: MemoryDocument): void;
  stats(doc: MemoryDocument): Stats;
  record(doc: MemoryDocument, entry: UndoEntry): void;
  rawInsert(
    doc: MemoryDocument,
    line: number,
    column: number,
    text: string,
  ): void;
  rawDelete(
    doc: MemoryDocument,
    startLine: number,
    startColumn: number,
    endLine: number,
    endColumn: number,
  ): string;
  insertEnd(
    line: number,
    column: number,
    text: string,
  ): { line: number; column: number };
  addDocument(
    name: string,
    path: string | null,
    text: string,
  ): MemoryDocument;
  addBytesDocument(
    name: string,
    path: string,
    bytes: Uint8Array,
  ): MemoryDocument;
  encodeDocument(doc: MemoryDocument): Uint8Array;
  createUntitled(): MemoryDocument;
}

export function createMemoryDocumentStore(
  seedDocs: readonly SeedDoc[] = [],
): MemoryDocumentStore {
  let nextId = 0;
  let untitledCounter = 0;
  const docs: MemoryDocument[] = [];

  const byId = (id: number): MemoryDocument => {
    const doc = docs.find((entry) => entry.id === id);
    if (!doc) throw new Error(`document ${id} is not open`);
    return doc;
  };

  const summaries = (): DocumentSummary[] =>
    docs.map((doc) => ({
      id: doc.id,
      kind: doc.kind,
      name: doc.name,
      path: doc.path,
      dirty: doc.dirty,
    }));

  /* Desktop position semantics (offset_of in the Tauri
   * commands): a line outside the document is an error, a
   * column past the line end clamps to the line end. Columns
   * count code points, as everywhere in the editor. */
  const validatePosition = (
    doc: MemoryDocument,
    line: number,
    column: number,
  ): { line: number; column: number } => {
    validateIndex(line, "line");
    validateIndex(column, "column");
    const text = doc.lines[line];
    if (text === undefined) {
      throw new Error(`line ${line} is outside the document`);
    }
    return { line, column: Math.min(column, Array.from(text).length) };
  };

  const assertText = (doc: MemoryDocument): void => {
    if (doc.kind === "image") {
      throw new Error(`${doc.name} is an image and cannot be edited`);
    }
  };

  const stats = (doc: MemoryDocument): Stats => {
    return {
      id: doc.id,
      kind: doc.kind,
      image_mime: doc.imageMime,
      name: doc.name,
      path: doc.path,
      bytes: doc.kind === "image" ? doc.savedBytes.length : doc.bytes,
      lines: doc.kind === "image" ? 0 : doc.lines.length,
      dirty: doc.dirty,
      journaled: false,
      recovered_transactions: 0,
      torn_tail: false,
      recovery_conflict: false,
      exists: doc.path !== null,
      undo_depth: doc.undoStack.length,
      redo_depth: doc.redoStack.length,
      encoding: doc.kind === "image" ? "" : doc.encoding,
      detection: doc.kind === "image" ? "" : doc.detection,
      decode_errors: doc.decodeErrors,
      line_ending: doc.kind === "image" ? "" : doc.lineEnding,
    };
  };
  const record = (doc: MemoryDocument, entry: UndoEntry): void => {
    doc.filter = null;
    doc.undoStack.push(entry);
    if (doc.undoStack.length > 200) doc.undoStack.shift();
    doc.redoStack.length = 0;
    doc.dirty = true;
  };
  const chars = (doc: MemoryDocument, line: number): string[] =>
    Array.from(doc.lines[line] ?? "");
  /* Raw edits without undo recording; the public operations
   * validate positions first and wrap them with inverse
   * entries. Byte length tracks the LF-joined text, so a
   * newline in inserted text counts one. */
  const rawInsert = (
    doc: MemoryDocument,
    line: number,
    column: number,
    text: string,
  ): void => {
    const parts = text.split("\n");
    const current = chars(doc, line);
    const before = current.slice(0, column).join("");
    const after = current.slice(column).join("");
    if (parts.length === 1) {
      doc.lines[line] = before + text + after;
    } else {
      const replacement = parts.map((part, index) => {
        if (index === 0) return before + part;
        if (index === parts.length - 1) return part + after;
        return part;
      });
      doc.lines.splice(line, 1, ...replacement);
    }
    doc.bytes += utf8Length(text);
  };
  const rawDelete = (
    doc: MemoryDocument,
    startLine: number,
    startColumn: number,
    endLine: number,
    endColumn: number,
  ): string => {
    const removed =
      startLine === endLine
        ? chars(doc, startLine).slice(startColumn, endColumn).join("")
        : [
            chars(doc, startLine).slice(startColumn).join(""),
            ...doc.lines.slice(startLine + 1, endLine),
            chars(doc, endLine).slice(0, endColumn).join(""),
          ].join("\n");
    const head = chars(doc, startLine).slice(0, startColumn).join("");
    const tail = chars(doc, endLine).slice(endColumn).join("");
    doc.lines.splice(startLine, endLine - startLine + 1, head + tail);
    doc.bytes -= utf8Length(removed);
    return removed;
  };
  /** End position of `text` inserted at (line, column). */
  const insertEnd = (
    line: number,
    column: number,
    text: string,
  ): { line: number; column: number } => {
    const parts = text.split("\n");
    const last = parts[parts.length - 1] ?? "";
    return parts.length === 1
      ? { line, column: column + Array.from(text).length }
      : { line: line + parts.length - 1, column: Array.from(last).length };
  };

  const addDocument = (
    name: string,
    path: string | null,
    text: string,
    init: DocumentInit = {},
  ): MemoryDocument => {
    const lineEnding = init.lineEnding ?? detectLineEnding(text);
    const normalized = applyLineEnding(text, "LF");
    const imageMime = init.imageMime ?? null;
    const doc: MemoryDocument = {
      id: ++nextId,
      kind: imageMime === null ? "text" : "image",
      imageMime,
      name,
      path,
      lines: imageMime === null ? normalized.split("\n") : [],
      bytes: imageMime === null ? utf8Length(normalized) : 0,
      undoStack: [],
      redoStack: [],
      dirty: false,
      encoding: init.encoding ?? "UTF-8",
      detection: init.detection ?? "valid UTF-8",
      decodeErrors: init.decodeErrors ?? false,
      lineEnding,
      filter: null,
      savedBytes:
        init.savedBytes ??
        encodeText(
          applyLineEnding(normalized, lineEnding),
          init.encoding ?? "UTF-8",
        ),
    };
    docs.push(doc);
    return doc;
  };

  const addBytesDocument = (
    name: string,
    path: string,
    bytes: Uint8Array,
  ): MemoryDocument => {
    const imageMime = imageMimeForName(name);
    if (imageMime !== null) {
      /* Raster bytes are never decoded as text. */
      return addDocument(name, path, "", { imageMime, savedBytes: bytes });
    }
    const { encoding, detection } = detectEncodingInfo(bytes);
    const { text, decodeErrors } = decodeBytes(bytes, encoding);
    return addDocument(name, path, text, {
      encoding,
      detection,
      decodeErrors,
      savedBytes: bytes,
    });
  };

  for (const seed of seedDocs) {
    if (seed.bytes) addBytesDocument(seed.name, seed.path, seed.bytes);
    else addDocument(seed.name, seed.path, seed.text);
  }

  /* Encodes the document as it would be written; throws on
   * characters the encoding cannot represent. */
  const encodeDocument = (doc: MemoryDocument): Uint8Array =>
    encodeText(
      applyLineEnding(doc.lines.join("\n"), doc.lineEnding),
      doc.encoding,
    );

  const createUntitled = (): MemoryDocument => {
    untitledCounter += 1;
    return addDocument(`Untitled-${untitledCounter}`, null, "");
  };

  return {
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
    createUntitled,
  };
}
