/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Workspace facet of the preview backend: picking files and
 * directories, the Files tree operations, and dropped-file
 * import over the document store and virtual tree. */

import type { MemoryDocumentStore } from "./memory-document";
import { pickDirectory, pickFiles } from "./memory-picker";
import {
  isUnder,
  joinPath,
  nameOf,
  parentOf,
  validateName,
} from "./memory-tree";
import type { MemoryTree } from "./memory-tree";
import type {
  DirectoryListing,
  DocumentBackend,
  ImportResult,
  Stats,
  WorkspaceBackend,
} from "./types";

type MemoryWorkspaceFacet = Pick<
  WorkspaceBackend,
  | "pickOpenFile"
  | "pickSaveFile"
  | "workspace"
  | "pickOpenDirectory"
  | "listDirectory"
  | "createEntry"
  | "renameEntry"
  | "transferEntry"
  | "deleteEntries"
  | "revealEntry"
> &
  Pick<DocumentBackend, "importFiles">;

export function createMemoryWorkspaceFacet(deps: {
  documents: MemoryDocumentStore;
  tree: MemoryTree;
}): MemoryWorkspaceFacet {
  const { documents, tree } = deps;
  const { docs, stats, addBytesDocument } = documents;

  return {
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
      const root = tree.workspaceRoot();
      return root === null ? null : tree.listing(root);
    },
    async pickOpenDirectory(): Promise<DirectoryListing | null> {
      const picked = await pickDirectory();
      if (!picked) return null;
      const { root, files, directories } = picked;
      return tree.adoptWorkspaceTree(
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
        path === tree.workspaceRoot() ||
        tree.hasDirectory(path) ||
        tree.filePaths().some((known) =>
          known.startsWith(`${path}/`),
        );
      if (!known) {
        throw new Error("The folder could not be opened.");
      }
      return tree.listing(path);
    },
    async createEntry(
      parent: string,
      name: string,
      isDirectory: boolean,
    ): Promise<string> {
      const segments = validateName(name, true);
      const path = joinPath(parent, segments.join("/"));
      if (tree.entryExists(path)) throw new Error(`${path} already exists`);
      tree.ensureDirectories(parentOf(path));
      if (isDirectory) {
        tree.addDirectory(path);
      } else if (typeof File !== "undefined") {
        tree.setFile(path, new File([], nameOf(path)));
      } else {
        tree.setFile(path, { name: nameOf(path) } as File);
      }
      return path;
    },
    async renameEntry(path: string, newName: string): Promise<string> {
      const [segment = ""] = validateName(newName, false);
      const target = joinPath(parentOf(path), segment);
      if (target === path) return path;
      if (tree.entryExists(target)) throw new Error(`${target} already exists`);
      if (!tree.entryExists(path) && !tree.isDirectoryPath(path)) {
        throw new Error(`${path} does not exist`);
      }
      tree.rewritePaths(path, target);
      return target;
    },
    async transferEntry(
      path: string,
      destinationDirectory: string,
      copy: boolean,
    ): Promise<string> {
      if (isUnder(destinationDirectory, path) && tree.isDirectoryPath(path)) {
        throw new Error("a folder cannot be moved into itself");
      }
      let target = joinPath(destinationDirectory, nameOf(path));
      if (target === path && !copy) return path;
      if (tree.entryExists(target)) {
        if (!copy) throw new Error(`${target} already exists`);
        target = tree.uniqueCopyPath(target);
      }
      tree.ensureDirectories(destinationDirectory);
      if (!copy) {
        tree.rewritePaths(path, target);
        return target;
      }
      for (const [known, file] of tree.fileEntries()) {
        if (isUnder(known, path)) {
          tree.setFile(target + known.slice(path.length), file);
        }
      }
      for (const known of tree.directoryPaths()) {
        if (isUnder(known, path)) {
          tree.addDirectory(target + known.slice(path.length));
        }
      }
      if (tree.isDirectoryPath(path)) tree.addDirectory(target);
      if (!tree.hasFile(target) && !tree.isDirectoryPath(path)) {
        /* Source exists only as an open document (seeded). */
        const doc = docs.find((entry) => entry.path === path);
        if (doc && typeof File !== "undefined") {
          tree.setFile(
            target,
            new File([doc.lines.join("\n")], nameOf(target)),
          );
        }
      }
      return target;
    },
    async deleteEntries(paths: string[]): Promise<void> {
      for (const path of paths) {
        for (const known of tree.filePaths()) {
          if (isUnder(known, path)) tree.deleteFile(known);
        }
        for (const known of tree.directoryPaths()) {
          if (isUnder(known, path)) tree.deleteDirectory(known);
        }
        for (let index = docs.length - 1; index >= 0; index -= 1) {
          const doc = docs[index];
          if (doc?.path && isUnder(doc.path, path)) docs.splice(index, 1);
        }
        const root = tree.workspaceRoot();
        if (root && isUnder(root, path)) {
          tree.setWorkspaceRoot(null);
        }
      }
    },
    async revealEntry(): Promise<void> {
      throw new Error("Reveal in File Manager is not available.");
    },
    async importFiles(
      directory: string | null,
      files: { path: string; file: File }[],
      directories: string[] = [],
    ): Promise<ImportResult> {
      if (directory !== null) {
        for (const dropped of directories) {
          tree.ensureDirectories(joinPath(directory, dropped));
        }
        for (const { path, file } of files) {
          const target = tree.uniqueCopyPath(joinPath(directory, path));
          tree.ensureDirectories(parentOf(target));
          tree.setFile(target, file);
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
          workspace: tree.adoptWorkspaceTree(root, files, directories),
        };
      }
      for (const dropped of directories) tree.ensureDirectories(dropped);
      const opened: Stats[] = [];
      for (const { path, file } of files) {
        const bytes = new Uint8Array(await file.arrayBuffer());
        let target = path;
        for (let n = 2; tree.entryExists(target); n += 1) {
          target = `${path} (${n})`;
        }
        tree.ensureDirectories(parentOf(target));
        tree.setFile(target, file);
        opened.push(stats(addBytesDocument(nameOf(target), target, bytes)));
      }
      return { opened, workspace: null };
    },
  };
}
