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

import { SETTINGS_TEMPLATE } from "@palim/settings";
import ignore from "ignore";
import type { Ignore } from "ignore";

import { searchEntries } from "./folder-search";
import type { FolderSearchEntry } from "./folder-search";

import {
  applyLineEnding,
  decodeBytes,
  detectEncodingInfo,
  detectLineEnding,
  encodeText,
} from "./encoding";
import { MAX_IMAGE_BYTES, imageDataUrl, imageMimeForName } from "./image";
import { inspectImage } from "./image-info";
import { ENCODINGS, FIND_LIMIT } from "./types";
import type { Detection } from "./encoding";
import type {
  Backend,
  DirectoryEntry,
  DirectoryListing,
  DocumentSummary,
  Encoding,
  EncodingMode,
  LineEnding,
  FilteredLine,
  FindResult,
  FolderSearchOptions,
  FolderSearchResult,
  ImageData,
  ImportResult,
  Match,
  ReplaceResult,
  SeedDoc,
  SettingsFile,
  SettingsFiles,
  SettingsScope,
  Stats,
  TailPollResult,
} from "./types";

/* Settings in the preview live in browser storage, not on a
 * filesystem; their paths say so. A scope that was never written
 * does not exist yet, exactly like a missing settings file on
 * the desktop. */

export const USER_SETTINGS_PATH = "~/.palim/settings.json";
export const WORKSPACE_SETTINGS_PATH = ".palim/settings.json";

const WORKSPACE_SETTINGS_SEED = `{
    // Workspace settings: these override user settings
    // for this project only.
    "keyBindings": [],
}
`;

const SETTINGS_STORAGE_KEYS: Record<SettingsScope, string> = {
  user: "palim.settings.user.v1",
  workspace: "palim.settings.workspace.v1",
};

function storedSettings(scope: SettingsScope): string | null {
  try {
    return window.localStorage.getItem(SETTINGS_STORAGE_KEYS[scope]);
  } catch {
    return null;
  }
}

function storeSettings(scope: SettingsScope, text: string): void {
  try {
    window.localStorage.setItem(SETTINGS_STORAGE_KEYS[scope], text);
  } catch {
    /* Storage unavailable: settings still apply this session. */
  }
}

function settingsScopeOf(path: string): SettingsScope | null {
  if (path === USER_SETTINGS_PATH) return "user";
  if (path === WORKSPACE_SETTINGS_PATH) return "workspace";
  return null;
}

/** One open document in the preview, with its own undo history. */
/** One undoable edit as inverse operations. Storing whole
 * line-array snapshots cost O(lines) pointers per keystroke;
 * an entry here holds only the text it inserted or removed. */
export interface UndoEntry {
  undo: (doc: MemoryDocument) => void;
  redo: (doc: MemoryDocument) => void;
}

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

export interface MemoryBackend extends Backend {
  kind: "memory";
  docs: MemoryDocument[];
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
function utf8Length(text: string): number {
  let bytes = 0;
  for (const char of text) {
    const code = char.codePointAt(0) ?? 0;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return bytes;
}

/** Opens the browser file or directory picker and resolves
 * with the picked files, or null on cancel. The input is
 * attached to the document (some browsers ignore clicks on
 * detached inputs). Where the `cancel` event is supported it
 * is the only cancel signal: focus can return to the window
 * before the browser finishes enumerating a picked directory
 * and fires `change`, so focus must not read as a cancel
 * there. Only without `cancel` does focus return with no
 * selection settle the promise, after a grace period for a
 * late `change`; a picker promise that never settles would
 * block every operation queued behind it. */
/** Directory paths in a selection-entry tree, root first. */
async function collectEntryDirectories(
  entries: readonly FileSystemEntry[],
): Promise<string[]> {
  const directories: string[] = [];
  const walk = async (
    entry: FileSystemEntry,
    prefix: string,
  ): Promise<void> => {
    if (!entry.isDirectory) return;
    const path = prefix ? `${prefix}/${entry.name}` : entry.name;
    directories.push(path);
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    for (;;) {
      const batch = await new Promise<FileSystemEntry[]>(
        (resolve, reject) => {
          reader.readEntries(resolve, reject);
        },
      );
      if (batch.length === 0) break;
      for (const child of batch) await walk(child, path);
    }
  };
  for (const entry of entries) await walk(entry, "");
  return directories;
}

interface PickedFiles {
  files: File[];
  /** Directory paths from the selection entries, when the
   * browser reports them; empty otherwise. */
  directories: string[];
}

function pickFiles(directory: boolean): Promise<PickedFiles | null> {
  return new Promise((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    if (directory) input.setAttribute("webkitdirectory", "");
    input.style.display = "none";
    const cancelSupported = "oncancel" in input;
    let settled = false;
    let focusTimer: number | undefined;
    const settle = (picked: PickedFiles | null): void => {
      if (settled) return;
      settled = true;
      window.clearTimeout(focusTimer);
      window.removeEventListener("focus", onFocus);
      input.remove();
      resolve(picked);
    };
    const onFocus = (): void => {
      focusTimer = window.setTimeout(() => {
        if (!input.files || input.files.length === 0) settle(null);
      }, 1000);
    };
    input.onchange = () => {
      /* An empty selection is a selection (an empty folder),
       * not a cancel; callers decide what it means. The file
       * list alone cannot name an empty folder, so the
       * selection entries are read too where the browser
       * reports them: they carry the folder's real name and
       * its empty subfolders. */
      const files = Array.from(input.files ?? []);
      const entries =
        (input as unknown as { webkitEntries?: FileSystemEntry[] })
          .webkitEntries ?? [];
      if (!directory || entries.length === 0) {
        settle({ files, directories: [] });
        return;
      }
      void collectEntryDirectories(entries).then(
        (directories) => settle({ files, directories }),
        () => settle({ files, directories: [] }),
      );
    };
    input.oncancel = () => settle(null);
    if (!cancelSupported) window.addEventListener("focus", onFocus);
    document.body.append(input);
    input.click();
  });
}

interface FileHandleLike {
  kind: "file";
  name: string;
  getFile(): Promise<File>;
}

interface DirectoryHandleLike {
  kind: "directory";
  name: string;
  values(): AsyncIterable<FileHandleLike | DirectoryHandleLike>;
}

interface PickedDirectory {
  root: string;
  files: File[];
  directories: string[];
}

/** Picks a directory. The File System Access API reports the
 * folder itself, so an empty folder opens under its real
 * name; the input picker reports files and, where available,
 * selection entries carrying that same name. Only a browser
 * that reports neither leaves an empty folder unnamed: its
 * root path and name are empty, entry paths are relative to
 * it, and no label is invented for it. Null on cancel. */
async function pickDirectory(): Promise<PickedDirectory | null> {
  const showDirectoryPicker = (
    window as unknown as {
      showDirectoryPicker?: () => Promise<DirectoryHandleLike>;
    }
  ).showDirectoryPicker;
  if (showDirectoryPicker) {
    try {
      const handle = await showDirectoryPicker.call(window);
      const files: File[] = [];
      const directories: string[] = [handle.name];
      const walk = async (
        directory: DirectoryHandleLike,
        prefix: string,
      ): Promise<void> => {
        for await (const entry of directory.values()) {
          const path = `${prefix}/${entry.name}`;
          if (entry.kind === "directory") {
            directories.push(path);
            await walk(entry, path);
          } else {
            const file = await entry.getFile();
            Object.defineProperty(file, "webkitRelativePath", {
              value: path,
            });
            files.push(file);
          }
        }
      };
      await walk(handle, handle.name);
      return { root: handle.name, files, directories };
    } catch (error) {
      if (error instanceof DOMException && error.name === "AbortError") {
        return null;
      }
      /* Blocked (for example inside a sandboxed frame): fall
       * through to the input picker. */
    }
  }
  const picked = await pickFiles(true);
  if (!picked) return null;
  const { files, directories } = picked;
  const entryRoot = directories[0];
  if (entryRoot) return { root: entryRoot, files, directories };
  const first = files[0];
  if (!first) return { root: "", files: [], directories: [] };
  const root = (first.webkitRelativePath || first.name).split("/")[0] ?? "";
  return { root, files, directories };
}

export function createMemoryBackend(
  seedDocs: readonly SeedDoc[] = [],
): MemoryBackend {
  let nextId = 0;
  let untitledCounter = 0;
  const docs: MemoryDocument[] = [];

  const settingsText: Record<SettingsScope, string | null> = {
    user: storedSettings("user"),
    workspace: storedSettings("workspace"),
  };
  const settingsPath = (scope: SettingsScope): string =>
    scope === "user" ? USER_SETTINGS_PATH : WORKSPACE_SETTINGS_PATH;
  const settingsFile = (scope: SettingsScope): SettingsFile => ({
    scope,
    path: settingsPath(scope),
    text: settingsText[scope] ?? "",
    exists: settingsText[scope] !== null,
    recovered: false,
  });
  const applySettingsText = (scope: SettingsScope, text: string): void => {
    settingsText[scope] = text;
    storeSettings(scope, text);
    const doc = docs.find((entry) => entry.path === settingsPath(scope));
    if (doc) {
      doc.lines = text.split("\n");
      doc.bytes = utf8Length(text);
      doc.filter = null;
      doc.savedBytes = encodeText(text, "UTF-8");
      doc.dirty = false;
    }
  };

  /* Picked directory tree. Files stay as File objects and are
   * read only when opened, so picking a large directory reads
   * nothing. No directory is open until the user picks one. */
  let workspaceRoot: string | null = null;
  const virtualFiles = new Map<string, File>();
  /* Folders with no files yet still exist in the tree. */
  const virtualDirectories = new Set<string>();
  const listDirectory = (path: string): DirectoryListing => {
    const prefix = path === "" || path.endsWith("/") ? path : `${path}/`;
    const entries = new Map<string, DirectoryEntry>();
    for (const known of [...virtualFiles.keys(), ...virtualDirectories]) {
      if (!known.startsWith(prefix)) continue;
      const rest = known.slice(prefix.length);
      if (!rest) continue;
      const slash = rest.indexOf("/");
      const name = slash === -1 ? rest : rest.slice(0, slash);
      const entryPath = prefix + name;
      if (!entries.has(entryPath)) {
        entries.set(entryPath, {
          name,
          path: entryPath,
          isDirectory: slash !== -1 || virtualDirectories.has(entryPath),
          isSymlink: false,
        });
      }
    }
    const sorted = [...entries.values()].sort((a, b) =>
      a.isDirectory === b.isDirectory
        ? a.name.localeCompare(b.name)
        : a.isDirectory
          ? -1
          : 1,
    );
    return {
      path,
      name: path.split("/").filter(Boolean).pop() ?? path,
      entries: sorted.slice(0, 2000),
      truncated: sorted.length > 2000,
    };
  };

  const byId = (id: number): MemoryDocument => {
    const doc = docs.find((entry) => entry.id === id);
    if (!doc) throw new Error(`document ${id} is not open`);
    return doc;
  };

  const assertText = (doc: MemoryDocument): void => {
    if (doc.kind === "image") {
      throw new Error(`${doc.name} is an image and cannot be edited`);
    }
  };

  /* Unsaved settings edits persist like a journal: reloading
   * the preview reapplies them, as journal recovery does on the
   * desktop. Persisting happens on edit, not on stats reads. */
  const persistSettings = (doc: MemoryDocument): void => {
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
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
   * wrap them with inverse entries. Byte length tracks the
   * LF-joined text, so a newline in inserted text counts one. */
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

  /* A saved document joins the picked-directory tree, so a
   * file created in the preview shows in Files like a picked
   * one and can be reopened from there. */
  const registerVirtualFile = (doc: MemoryDocument): void => {
    if (!doc.path || settingsScopeOf(doc.path)) return;
    if (typeof File === "undefined") return;
    ensureDirectories(parentOf(doc.path));
    virtualFiles.set(
      doc.path,
      new File([doc.savedBytes.buffer as ArrayBuffer], doc.name),
    );
  };

  const markSaved = (doc: MemoryDocument): void => {
    doc.savedBytes = encodeDocument(doc);
    doc.dirty = false;
    registerVirtualFile(doc);
    const scope = doc.path === null ? null : settingsScopeOf(doc.path);
    if (scope) {
      settingsText[scope] = doc.lines.join("\n");
      storeSettings(scope, settingsText[scope]);
    }
  };


  /* ---- Virtual-tree file operations (Files panel) ---- */

  const parentOf = (path: string): string => {
    const slash = path.lastIndexOf("/");
    return slash === -1 ? "" : path.slice(0, slash);
  };
  const joinPath = (parent: string, name: string): string =>
    parent ? `${parent}/${name}` : name;
  const nameOf = (path: string): string =>
    path.split("/").filter(Boolean).pop() ?? path;
  const isUnder = (path: string, root: string): boolean =>
    path === root || path.startsWith(`${root}/`);
  const entryExists = (path: string): boolean =>
    virtualFiles.has(path) ||
    virtualDirectories.has(path) ||
    docs.some((doc) => doc.path === path);
  const isDirectoryPath = (path: string): boolean =>
    virtualDirectories.has(path) ||
    [...virtualFiles.keys()].some((known) => known.startsWith(`${path}/`));
  const ensureDirectories = (path: string): void => {
    let current = "";
    for (const part of path.split("/").filter(Boolean)) {
      current = current ? `${current}/${part}` : part;
      virtualDirectories.add(current);
    }
  };
  /* Registers a picked or dropped folder as the workspace.
   * Replacing the workspace replaces only its own tree: files
   * of a previously opened directory stay addressable for the
   * documents still open from it. */
  const adoptWorkspaceTree = (
    root: string,
    files: readonly { path: string; file: File }[],
    directories: readonly string[],
  ): DirectoryListing => {
    /* An unnamed root lists entry paths relative to itself,
     * so a previous tree would show inside it; replacing the
     * workspace with an unnamed folder clears that tree. Open
     * documents stay open and addressable by id. */
    for (const path of [...virtualFiles.keys()]) {
      if (root === "" || isUnder(path, root)) virtualFiles.delete(path);
    }
    for (const path of [...virtualDirectories]) {
      if (root === "" || isUnder(path, root)) virtualDirectories.delete(path);
    }
    for (const directory of directories) {
      virtualDirectories.add(directory);
    }
    for (const { path, file } of files) {
      virtualFiles.set(path, file);
      ensureDirectories(parentOf(path));
    }
    virtualDirectories.add(root);
    workspaceRoot = root;
    return listDirectory(root);
  };
  const validateName = (name: string, allowSegments: boolean): string[] => {
    const segments = name.split(/[\\/]/).filter(Boolean);
    if (
      segments.length === 0 ||
      segments.some((segment) => segment === "." || segment === "..") ||
      (!allowSegments && segments.length !== 1)
    ) {
      throw new Error(`"${name}" is not a valid file name`);
    }
    return segments;
  };
  /* Rewrites every path under `from` to `to`: virtual files,
   * folders, open documents, and the workspace root. */
  const rewritePaths = (from: string, to: string): void => {
    for (const [path, file] of [...virtualFiles]) {
      if (isUnder(path, from)) {
        virtualFiles.delete(path);
        virtualFiles.set(to + path.slice(from.length), file);
      }
    }
    for (const path of [...virtualDirectories]) {
      if (isUnder(path, from)) {
        virtualDirectories.delete(path);
        virtualDirectories.add(to + path.slice(from.length));
      }
    }
    for (const doc of docs) {
      if (doc.path && isUnder(doc.path, from)) {
        doc.path = to + doc.path.slice(from.length);
        doc.name = nameOf(doc.path);
      }
    }
    if (workspaceRoot && isUnder(workspaceRoot, from)) {
      workspaceRoot = to + workspaceRoot.slice(from.length);
    }
  };
  const uniqueCopyPath = (path: string): string => {
    if (!entryExists(path)) return path;
    const parent = parentOf(path);
    const name = nameOf(path);
    const dot = name.lastIndexOf(".");
    const stem = dot > 0 ? name.slice(0, dot) : name;
    const extension = dot > 0 ? name.slice(dot) : "";
    for (let n = 1; ; n += 1) {
      const candidate = joinPath(
        parent,
        `${stem} copy${n > 1 ? ` ${n}` : ""}${extension}`,
      );
      if (!entryExists(candidate)) return candidate;
    }
  };

  const backend: MemoryBackend = {
    kind: "memory",
    docs,
    async open(path: string): Promise<Stats> {
      const existing = docs.find((entry) => entry.path === path);
      if (existing) return stats(existing);
      const scope = settingsScopeOf(path);
      if (scope) {
        return stats(
          addDocument(
            `settings.json (${scope === "user" ? "User" : "Workspace"})`,
            path,
            settingsText[scope] ?? "",
          ),
        );
      }
      const virtual = virtualFiles.get(path);
      if (!virtual) {
        throw new Error("The file could not be opened.");
      }
      const bytes = new Uint8Array(await virtual.arrayBuffer());
      return stats(
        addBytesDocument(path.split(/[\\/]/).pop() || path, path, bytes),
      );
    },
    async newDocument(): Promise<Stats> {
      untitledCounter += 1;
      return stats(addDocument(`Untitled-${untitledCounter}`, null, ""));
    },
    async activate(id: number): Promise<Stats> {
      return stats(byId(id));
    },
    async listDocuments(): Promise<DocumentSummary[]> {
      return docs.map((doc) => ({
        id: doc.id,
        kind: doc.kind,
        name: doc.name,
        path: doc.path,
        dirty: doc.dirty,
      }));
    },
    async close(id: number): Promise<DocumentSummary[]> {
      const index = docs.findIndex((entry) => entry.id === id);
      if (index !== -1) docs.splice(index, 1);
      return this.listDocuments();
    },
    async getLines(id: number, start: number, count: number): Promise<string[]> {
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
      if (!text) return stats(doc);
      const end = insertEnd(line, column, text);
      record(doc, {
        undo: (target) =>
          rawDelete(target, line, column, end.line, end.column),
        redo: (target) => rawInsert(target, line, column, text),
      });
      rawInsert(doc, line, column, text);
      persistSettings(doc);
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
      if (startLine === endLine && startColumn === endColumn) {
        return stats(doc);
      }
      const removed = rawDelete(
        doc,
        startLine,
        startColumn,
        endLine,
        endColumn,
      );
      record(doc, {
        undo: (target) => rawInsert(target, startLine, startColumn, removed),
        redo: (target) =>
          rawDelete(target, startLine, startColumn, endLine, endColumn),
      });
      persistSettings(doc);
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
        persistSettings(doc);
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
        persistSettings(doc);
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
      const path =
        workspaceRoot &&
        !rawPath.startsWith(`${workspaceRoot}/`) &&
        !rawPath.includes("://") &&
        !settingsScopeOf(rawPath)
          ? `${workspaceRoot}/${rawPath.replace(/^\/+/, "")}`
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
      doc.name = path.split(/[\\/]/).pop() || path;
      doc.savedBytes = savedBytes;
      doc.dirty = false;
      registerVirtualFile(doc);
      const scope = settingsScopeOf(path);
      if (scope) {
        settingsText[scope] = doc.lines.join("\n");
        storeSettings(scope, settingsText[scope]);
      }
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
      /* Only changed lines are rewritten and remembered for
       * undo; untouched lines keep their string identity. */
      const changed: { line: number; before: string; after: string }[] = [];
      let replaced = 0;
      doc.lines.forEach((line, index) => {
        if (!line.includes(query)) return;
        const parts = line.split(query);
        replaced += parts.length - 1;
        changed.push({ line: index, before: line, after: parts.join(replacement) });
      });
      if (replaced > 0) {
        const apply = (
          target: MemoryDocument,
          pick: (entry: (typeof changed)[number]) => string,
        ): void => {
          for (const entry of changed) {
            target.bytes +=
              utf8Length(pick(entry)) -
              utf8Length(target.lines[entry.line] ?? "");
            target.lines[entry.line] = pick(entry);
          }
        };
        record(doc, {
          undo: (target) => apply(target, (entry) => entry.before),
          redo: (target) => apply(target, (entry) => entry.after),
        });
        apply(doc, (entry) => entry.after);
        persistSettings(doc);
      }
      return { stats: stats(doc), replaced };
    },
    async find(id: number, query: string): Promise<FindResult> {
      const doc = byId(id);
      assertText(doc);
      const matches: Match[] = [];
      let total = 0;
      if (!query) return { matches, total };
      /* Offset is a document byte offset, as the Rust core
       * reports, not a line-local character index. */
      let lineStart = 0;
      doc.lines.forEach((text, line) => {
        let from = 0;
        for (;;) {
          const at = text.indexOf(query, from);
          if (at === -1) break;
          total += 1;
          if (matches.length < FIND_LIMIT) {
            matches.push({
            line,
            column: Array.from(text.slice(0, at)).length,
            offset:
              lineStart + utf8Length(text.slice(0, at)),
          });
          }
          from = at + Math.max(1, query.length);
        }
        lineStart += utf8Length(text) + 1;
      });
      return { matches, total };
    },
    async searchFolder(
      root: string,
      query: string,
      options: FolderSearchOptions,
    ): Promise<FolderSearchResult> {
      const empty: FolderSearchResult = {
        matches: [],
        total: 0,
        files: 0,
        truncated: false,
        skippedFiles: 0,
      };
      if (!query) return empty;
      const prefix = root === "" ? "" : `${root}/`;
      const known =
        root === workspaceRoot ||
        virtualDirectories.has(root) ||
        [...virtualFiles.keys()].some((path) => path.startsWith(prefix)) ||
        docs.some((doc) => doc.path?.startsWith(prefix));
      if (!known) throw new Error(`${root} is not a directory`);
      /* Ignore files anywhere in the tree, matched with the
       * `ignore` package (gitignore semantics). The deepest
       * matcher that decides a path wins, as in git. */
      interface Matcher {
        dir: string;
        matcher: Ignore;
      }
      const matchers: Matcher[] = [];
      for (const [path, file] of virtualFiles) {
        if (!path.startsWith(prefix)) continue;
        const name = nameOf(path);
        if (name !== ".gitignore" && name !== ".ignore") continue;
        if (typeof file.arrayBuffer !== "function") continue;
        const bytes = new Uint8Array(await file.arrayBuffer());
        const { encoding } = detectEncodingInfo(bytes);
        const { text } = decodeBytes(bytes, encoding);
        const dir = parentOf(path.slice(prefix.length));
        matchers.push({ dir, matcher: ignore().add(text) });
      }
      matchers.sort((a, b) => b.dir.length - a.dir.length);
      const isIgnored = (relativePath: string): boolean => {
        if (relativePath.split("/").includes(".git")) return true;
        if (relativePath.endsWith(".palim-journal")) return true;
        for (const { dir, matcher } of matchers) {
          const sub =
            dir === ""
              ? relativePath
              : relativePath.startsWith(`${dir}/`)
                ? relativePath.slice(dir.length + 1)
                : null;
          if (!sub) continue;
          const verdict = matcher.test(sub);
          if (verdict.ignored) return true;
          if (verdict.unignored) return false;
        }
        return false;
      };
      /* Open documents are searched from memory, dirty or not,
       * so unsaved edits are what results describe; their
       * virtual files are skipped. */
      const entries: FolderSearchEntry[] = [];
      const openPaths = new Set<string>();
      for (const doc of docs) {
        if (!doc.path?.startsWith(prefix) || doc.kind === "image") continue;
        /* Relative paths carry no root prefix, so membership
         * in an unnamed workspace is the virtual tree itself;
         * documents from elsewhere stay out of its search. */
        if (root === "" && !virtualFiles.has(doc.path)) continue;
        openPaths.add(doc.path);
        const relativePath = doc.path.slice(prefix.length);
        if (isIgnored(relativePath)) continue;
        entries.push({
          path: doc.path,
          relativePath,
          text: doc.lines.join("\n"),
        });
      }
      let skippedFiles = 0;
      const candidates = [...virtualFiles.entries()]
        .filter(([path]) => path.startsWith(prefix) && !openPaths.has(path))
        .sort(([a], [b]) => a.localeCompare(b));
      for (const [path, file] of candidates) {
        const relativePath = path.slice(prefix.length);
        if (isIgnored(relativePath)) continue;
        if (typeof file.arrayBuffer !== "function") continue;
        if (file.size > 64 * 1024 * 1024) {
          skippedFiles += 1;
          continue;
        }
        const bytes = new Uint8Array(await file.arrayBuffer());
        const { encoding } = detectEncodingInfo(bytes);
        const wide =
          encoding.startsWith("UTF-16") || encoding.startsWith("UTF-32");
        if (!wide && bytes.subarray(0, 8192).includes(0)) continue;
        const { text } = decodeBytes(bytes, encoding);
        entries.push({ path, relativePath, text });
      }
      const result = searchEntries(entries, query, options);
      return { ...result, skippedFiles };
    },
    async setFilter(
      id: number,
      query: string | null,
    ): Promise<{ total: number }> {
      const doc = byId(id);
      assertText(doc);
      if (query === null || query === "") {
        doc.filter = null;
        return { total: doc.lines.length };
      }
      const matched: number[] = [];
      doc.lines.forEach((text, line) => {
        if (text.includes(query)) matched.push(line);
      });
      const lines = Uint32Array.from(matched);
      doc.filter = { query, lines };
      return { total: lines.length };
    },
    async getFilteredLines(
      id: number,
      startRow: number,
      count: number,
    ): Promise<FilteredLine[]> {
      const doc = byId(id);
      if (!doc.filter) return [];
      return Array.from(
        doc.filter.lines.subarray(startRow, startRow + count),
        (line) => ({ line, text: doc.lines[line] ?? "" }),
      );
    },
    async rowOfLine(id: number, line: number): Promise<number | null> {
      const doc = byId(id);
      if (!doc.filter) return line;
      const lines = doc.filter.lines;
      let low = 0;
      let high = lines.length - 1;
      while (low <= high) {
        const mid = (low + high) >> 1;
        const value = lines[mid] ?? -1;
        if (value === line) return mid;
        if (value < line) low = mid + 1;
        else high = mid - 1;
      }
      return null;
    },
    async pollTail(id: number): Promise<TailPollResult> {
      assertText(byId(id));
      /* No file exists behind a preview document; following is
       * honestly unavailable, never simulated. */
      const doc = byId(id);
      return {
        outcome: "changed",
        stats: stats(doc),
        appendedLines: 0,
        filterTotal: doc.filter ? doc.filter.lines.length : null,
      };
    },
    async pickOpenFile(): Promise<Stats | null> {
      /* The preview has no filesystem path to hand back, so the
       * picked file is read into a new in-memory document under
       * an explicit preview path. */
      const picked = await pickFiles(false);
      const file = picked?.files[0];
      if (!file) return null;
      const buffer = await file.arrayBuffer().catch(() => null);
      if (!buffer) return null;
      /* Same-name picks get distinct preview paths, so tabs
       * never alias each other. */
      let path = file.name;
      for (let n = 2; docs.some((entry) => entry.path === path); n += 1) {
        path = `${file.name} (${n})`;
      }
      return stats(addBytesDocument(file.name, path, new Uint8Array(buffer)));
    },
    async pickSaveFile(): Promise<string | null> {
      return null;
    },
    async workspace(): Promise<DirectoryListing | null> {
      return workspaceRoot === null ? null : listDirectory(workspaceRoot);
    },
    async pickOpenDirectory(): Promise<DirectoryListing | null> {
      const picked = await pickDirectory();
      if (!picked) return null;
      const { root, files, directories } = picked;
      return adoptWorkspaceTree(
        root,
        files.map((file) => ({
          path: (file.webkitRelativePath || file.name).replace(/^\/+/, ""),
          file,
        })),
        directories,
      );
    },
    async listDirectory(path: string): Promise<DirectoryListing> {
      const known =
        path === workspaceRoot ||
        virtualDirectories.has(path) ||
        [...virtualFiles.keys()].some((known) =>
          known.startsWith(`${path}/`),
        );
      if (!known) {
        throw new Error("The folder could not be opened.");
      }
      return listDirectory(path);
    },
    async createEntry(
      parent: string,
      name: string,
      isDirectory: boolean,
    ): Promise<string> {
      const segments = validateName(name, true);
      const path = joinPath(parent, segments.join("/"));
      if (entryExists(path)) throw new Error(`${path} already exists`);
      ensureDirectories(parentOf(path));
      if (isDirectory) {
        virtualDirectories.add(path);
      } else if (typeof File !== "undefined") {
        virtualFiles.set(path, new File([], nameOf(path)));
      } else {
        virtualFiles.set(path, { name: nameOf(path) } as File);
      }
      return path;
    },
    async renameEntry(path: string, newName: string): Promise<string> {
      const [segment = ""] = validateName(newName, false);
      const target = joinPath(parentOf(path), segment);
      if (target === path) return path;
      if (entryExists(target)) throw new Error(`${target} already exists`);
      if (!entryExists(path) && !isDirectoryPath(path)) {
        throw new Error(`${path} does not exist`);
      }
      rewritePaths(path, target);
      return target;
    },
    async transferEntry(
      path: string,
      destinationDirectory: string,
      copy: boolean,
    ): Promise<string> {
      if (isUnder(destinationDirectory, path) && isDirectoryPath(path)) {
        throw new Error("a folder cannot be moved into itself");
      }
      let target = joinPath(destinationDirectory, nameOf(path));
      if (target === path && !copy) return path;
      if (entryExists(target)) {
        if (!copy) throw new Error(`${target} already exists`);
        target = uniqueCopyPath(target);
      }
      ensureDirectories(destinationDirectory);
      if (!copy) {
        rewritePaths(path, target);
        return target;
      }
      for (const [known, file] of [...virtualFiles]) {
        if (isUnder(known, path)) {
          virtualFiles.set(target + known.slice(path.length), file);
        }
      }
      for (const known of [...virtualDirectories]) {
        if (isUnder(known, path)) {
          virtualDirectories.add(target + known.slice(path.length));
        }
      }
      if (isDirectoryPath(path)) virtualDirectories.add(target);
      if (!virtualFiles.has(target) && !isDirectoryPath(path)) {
        /* Source exists only as an open document (seeded). */
        const doc = docs.find((entry) => entry.path === path);
        if (doc && typeof File !== "undefined") {
          virtualFiles.set(
            target,
            new File([doc.lines.join("\n")], nameOf(target)),
          );
        }
      }
      return target;
    },
    async deleteEntries(paths: string[]): Promise<void> {
      for (const path of paths) {
        for (const known of [...virtualFiles.keys()]) {
          if (isUnder(known, path)) virtualFiles.delete(known);
        }
        for (const known of [...virtualDirectories]) {
          if (isUnder(known, path)) virtualDirectories.delete(known);
        }
        for (let index = docs.length - 1; index >= 0; index -= 1) {
          const doc = docs[index];
          if (doc?.path && isUnder(doc.path, path)) docs.splice(index, 1);
        }
        if (workspaceRoot && isUnder(workspaceRoot, path)) {
          workspaceRoot = null;
        }
      }
    },
    async revealEntry(): Promise<void> {
      throw new Error("Reveal in File Manager is not available.");
    },
    async reorderDocuments(ids: number[]): Promise<DocumentSummary[]> {
      const byIdMap = new Map(docs.map((doc) => [doc.id, doc]));
      const ordered = ids
        .map((id) => byIdMap.get(id))
        .filter((doc): doc is MemoryDocument => doc !== undefined);
      for (const doc of docs) {
        if (!ordered.includes(doc)) ordered.push(doc);
      }
      docs.splice(0, docs.length, ...ordered);
      return this.listDocuments();
    },
    async importFiles(
      directory: string | null,
      files: { path: string; file: File }[],
      directories: string[] = [],
    ): Promise<ImportResult> {
      if (directory !== null) {
        for (const dropped of directories) {
          ensureDirectories(joinPath(directory, dropped));
        }
        for (const { path, file } of files) {
          const target = uniqueCopyPath(joinPath(directory, path));
          ensureDirectories(parentOf(target));
          virtualFiles.set(target, file);
        }
        return { opened: [], workspace: null };
      }
      /* A single dropped folder becomes the workspace under
       * its real name, empty or not; loose files open. */
      const roots = directories.filter(
        (dropped) =>
          !directories.some(
            (other) => other !== dropped && dropped.startsWith(`${other}/`),
          ),
      );
      const root = roots.length === 1 ? roots[0] : undefined;
      if (root && files.every(({ path }) => isUnder(path, root))) {
        return {
          opened: [],
          workspace: adoptWorkspaceTree(root, files, directories),
        };
      }
      for (const dropped of directories) ensureDirectories(dropped);
      const opened: Stats[] = [];
      for (const { path, file } of files) {
        const bytes = new Uint8Array(await file.arrayBuffer());
        let target = path;
        for (let n = 2; entryExists(target); n += 1) {
          target = `${path} (${n})`;
        }
        ensureDirectories(parentOf(target));
        virtualFiles.set(target, file);
        opened.push(stats(addBytesDocument(nameOf(target), target, bytes)));
      }
      return { opened, workspace: null };
    },
    async loadSettings(): Promise<SettingsFiles> {
      return {
        user: settingsFile("user"),
        workspace: settingsFile("workspace"),
      };
    },
    async writeSettings(
      scope: SettingsScope,
      text: string,
    ): Promise<SettingsFile> {
      if (docs.some((entry) => entry.path === settingsPath(scope))) {
        throw new Error(
          "settings document is open; edit it in the editor",
        );
      }
      applySettingsText(scope, text);
      return settingsFile(scope);
    },
    async ensureSettings(scope: SettingsScope): Promise<SettingsFile> {
      if (settingsText[scope] === null) {
        applySettingsText(
          scope,
          scope === "user" ? SETTINGS_TEMPLATE : WORKSPACE_SETTINGS_SEED,
        );
      }
      return settingsFile(scope);
    },
    /* No subprocesses in a browser tab: language servers are a
     * desktop capability, reported as such. */
    async lspStatus() {
      return {
        state: "unsupported" as const,
        server: null,
        language: null,
        message: "",
      };
    },
    async lspDiagnostics() {
      return [];
    },
    async lspCompletion() {
      return [];
    },
    async lspHover() {
      return null;
    },
    async lspDefinition() {
      return [];
    },
    async lspPrepareRename() {
      return null;
    },
    async lspRename() {
      return { files: [] };
    },
    async lspReferences() {
      return [];
    },
    async lspCodeActions() {
      return [];
    },
    async lspResolveCodeAction(_id, action) {
      return action;
    },
    async lspExecuteCommand() {
      return { files: 0, edits: 0, savedFiles: 0 };
    },
    async lspApplyEdit() {
      return { files: 0, edits: 0, savedFiles: 0 };
    },
    async lspSignatureHelp() {
      return null;
    },
    /* No filesystem in a browser tab: Git is a desktop
     * capability, reported as such instead of faked. */
    async gitStatus() {
      return {
        state: "unavailable" as const,
        message: "Git is available in the desktop app",
        root: null,
        branch: null,
        detached: null,
        unborn: false,
        upstream: null,
        ahead: 0,
        behind: 0,
        operation: null,
        entries: [],
        stagedTotal: 0,
        unstagedTotal: 0,
        untrackedTotal: 0,
        conflictedTotal: 0,
        truncated: false,
      };
    },
    async gitDiff(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitStage(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitUnstage(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitCommit(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    /* No filesystem in a browser tab: database browsing is a
     * desktop capability, reported as such instead of faked. */
    async dbPickOpen(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbOpen(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbClose(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbSchema(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbTablePage(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbQuery(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbOpenWritable(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbConnectPostgres(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbExecute(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbBegin(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbCommit(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    async dbRollback(): Promise<never> {
      throw new Error("Database browsing is available in the desktop app");
    },
    /* Branches, stash, and remotes need a real repository:
     * desktop capabilities, reported as such. */
    async gitBranches(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitCreateBranch(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitSwitchBranch(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitDeleteBranch(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitStashList(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitStashPush(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitStashPop(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitStashDrop(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitRemotes(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitFetch(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async gitPush(): Promise<never> {
      throw new Error("Git is available in the desktop app");
    },
    async pickFilePath(): Promise<null> {
      return null;
    },
    async pickDirectoryPath(): Promise<null> {
      return null;
    },
    /* Merge review, agent transactions, and plugins run in
     * the desktop core; the preview reports that honestly
     * instead of faking sessions. */
    async mergeStart(): Promise<never> {
      throw new Error("Merge review is available in the desktop app");
    },
    async mergeApply(): Promise<never> {
      throw new Error("Merge review is available in the desktop app");
    },
    async mergeDiscard(): Promise<never> {
      throw new Error("Merge review is available in the desktop app");
    },
    async agentPropose(): Promise<never> {
      throw new Error("Agent review is available in the desktop app");
    },
    async agentApply(): Promise<never> {
      throw new Error("Agent review is available in the desktop app");
    },
    async agentDiscard(): Promise<never> {
      throw new Error("Agent review is available in the desktop app");
    },
    async agentRollback(): Promise<never> {
      throw new Error("Agent review is available in the desktop app");
    },
    async agentDiscardApplied(): Promise<never> {
      throw new Error("Agent review is available in the desktop app");
    },
    async reviewList() {
      return { merges: [], proposals: [], applied: [] };
    },
    async pluginInspect(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginInstall(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginList() {
      return [];
    },
    async pluginEnable(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginDisable(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginUninstall(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginCall(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
    async pluginCallText(): Promise<never> {
      throw new Error("Plugins are available in the desktop app");
    },
  };
  return backend;
}
