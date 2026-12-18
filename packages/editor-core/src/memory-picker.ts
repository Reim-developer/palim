/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Browser file and directory pickers for the preview backend.
 * A pick resolves with the chosen files, or null on cancel. */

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

export interface PickedFiles {
  files: File[];
  /** Directory paths from the selection entries, when the
   * browser reports them; empty otherwise. */
  directories: string[];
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
export function pickFiles(directory: boolean): Promise<PickedFiles | null> {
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

export interface PickedDirectory {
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
export async function pickDirectory(): Promise<PickedDirectory | null> {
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
