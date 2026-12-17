/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Browser file drop collection: dropped folders arrive as
 * FileSystemEntry trees, plain files as a FileList. Both
 * flatten to (relative path, File) pairs for import. On the
 * desktop, Tauri's native drag-drop event carries real paths
 * instead and this module is not used. */

export interface DroppedFile {
  path: string;
  file: File;
}

async function walkEntry(
  entry: FileSystemEntry,
  prefix: string,
  out: DroppedFile[],
): Promise<void> {
  const path = prefix ? `${prefix}/${entry.name}` : entry.name;
  if (entry.isFile) {
    const file = await new Promise<File>((resolve, reject) => {
      (entry as FileSystemFileEntry).file(resolve, reject);
    });
    out.push({ path, file });
    return;
  }
  if (entry.isDirectory) {
    const reader = (entry as FileSystemDirectoryEntry).createReader();
    for (;;) {
      const batch = await new Promise<FileSystemEntry[]>((resolve, reject) => {
        reader.readEntries(resolve, reject);
      });
      if (batch.length === 0) break;
      for (const child of batch) await walkEntry(child, path, out);
    }
  }
}

export async function collectDroppedFiles(
  transfer: DataTransfer,
): Promise<DroppedFile[]> {
  const out: DroppedFile[] = [];
  const entries = [...transfer.items]
    .filter((item) => item.kind === "file")
    .map((item) => item.webkitGetAsEntry?.() ?? null);
  if (entries.some((entry) => entry !== null)) {
    for (const entry of entries) {
      if (entry) await walkEntry(entry, "", out);
    }
    return out;
  }
  for (const file of transfer.files) {
    out.push({ path: file.webkitRelativePath || file.name, file });
  }
  return out;
}

/** Internal tree drag payload type, shared with the editor
 * surface so dragging a file onto the editor opens it. */
export const PALIM_PATHS_TYPE = "application/x-palim-paths";
