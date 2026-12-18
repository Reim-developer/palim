/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The picked-directory tree of the preview backend. Files stay
 * as File objects and are read only when opened, so picking a
 * large directory reads nothing. */

import type { MemoryDocument } from "./memory-document";
import { settingsScopeOf } from "./memory-settings";
import type { DirectoryEntry, DirectoryListing } from "./types";

export const parentOf = (path: string): string => {
  const slash = path.lastIndexOf("/");
  return slash === -1 ? "" : path.slice(0, slash);
};
export const joinPath = (parent: string, name: string): string =>
  parent ? `${parent}/${name}` : name;
export const nameOf = (path: string): string =>
  path.split(/[\\/]/).filter(Boolean).pop() ?? path;
export const isUnder = (path: string, root: string): boolean =>
  path === root || path.startsWith(`${root}/`);

export const validateName = (
  name: string,
  allowSegments: boolean,
): string[] => {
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

/** The virtual tree: workspace root, files, and folders. */
export interface MemoryTree {
  workspaceRoot(): string | null;
  setWorkspaceRoot(root: string | null): void;
  listing(path: string): DirectoryListing;
  adoptWorkspaceTree(
    root: string,
    files: readonly { path: string; file: File }[],
    directories: readonly string[],
  ): DirectoryListing;
  registerVirtualFile(doc: MemoryDocument): void;
  file(path: string): File | undefined;
  hasFile(path: string): boolean;
  setFile(path: string, file: File): void;
  deleteFile(path: string): void;
  filePaths(): string[];
  fileEntries(): [string, File][];
  hasDirectory(path: string): boolean;
  addDirectory(path: string): void;
  deleteDirectory(path: string): void;
  directoryPaths(): string[];
  entryExists(path: string): boolean;
  isDirectoryPath(path: string): boolean;
  ensureDirectories(path: string): void;
  rewritePaths(from: string, to: string): void;
  uniqueCopyPath(path: string): string;
}

export function createMemoryTree(docs: MemoryDocument[]): MemoryTree {
  /* Picked directory tree. Files stay as File objects and are
   * read only when opened, so picking a large directory reads
   * nothing. No directory is open until the user picks one. */
  let workspaceRoot: string | null = null;
  const virtualFiles = new Map<string, File>();
  /* Folders with no files yet still exist in the tree. */
  const virtualDirectories = new Set<string>();
  const listing = (path: string): DirectoryListing => {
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
      name: nameOf(path),
      entries: sorted.slice(0, 2000),
      truncated: sorted.length > 2000,
    };
  };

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
    return listing(root);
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

  return {
    workspaceRoot: () => workspaceRoot,
    setWorkspaceRoot: (root) => {
      workspaceRoot = root;
    },
    listing,
    adoptWorkspaceTree,
    registerVirtualFile,
    file: (path) => virtualFiles.get(path),
    hasFile: (path) => virtualFiles.has(path),
    setFile: (path, file) => {
      virtualFiles.set(path, file);
    },
    deleteFile: (path) => {
      virtualFiles.delete(path);
    },
    filePaths: () => [...virtualFiles.keys()],
    fileEntries: () => [...virtualFiles.entries()],
    hasDirectory: (path) => virtualDirectories.has(path),
    addDirectory: (path) => {
      virtualDirectories.add(path);
    },
    deleteDirectory: (path) => {
      virtualDirectories.delete(path);
    },
    directoryPaths: () => [...virtualDirectories],
    entryExists,
    isDirectoryPath,
    ensureDirectories,
    rewritePaths,
    uniqueCopyPath,
  };
}
