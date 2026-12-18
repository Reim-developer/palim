<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import ContextMenu from "@/components/ContextMenu.svelte";
  import type { ContextMenuItem } from "@/components/ContextMenu.svelte";
  import Icon from "@/components/Icon.svelte";
  import GitPanel from "@/components/GitPanel.svelte";
  import PluginsPanel from "@/components/PluginsPanel.svelte";
  import ReviewPanel from "@/components/ReviewPanel.svelte";
  import DatabasePanel from "@/components/DatabasePanel.svelte";
  import SearchPanel from "@/components/SearchPanel.svelte";
  import SettingsPanel from "@/components/SettingsPanel.svelte";
  import { imageMimeForName } from "@palim/editor-core";
  import type { DirectoryEntry } from "@palim/editor-core";
  import { focusEditor, focusSearchQuery } from "@/lib/dom";
  import { fileIconClass } from "@/lib/file-icons";
  import { collectDroppedFiles, PALIM_PATHS_TYPE } from "@/lib/drop";
  import { editor } from "@/state/editor.svelte";
  import type { PanelId } from "@/state/editor.svelte";

  let { width }: { width: number } = $props();

  const PANEL_TITLES: Record<PanelId, string> = {
    files: "Files",
    search: "Search",
    git: "Git",
    database: "Database",
    review: "Review",
    plugins: "Plugins",
    layers: "Layers",
    settings: "Settings",
  };

  /* Visible tree rows, flattened from the lazily listed
   * directories. A truncated level says so in place. */
  interface TreeRow {
    entry: DirectoryEntry | null;
    depth: number;
    note: string;
  }

  /* A workspace whose name the picker could not report has
   * no root row: its entries sit at the top level and no
   * label stands in for the folder. */
  const hasRootRow = $derived(
    editor.workspacePath !== null && editor.workspaceName !== "",
  );
  const childDepth = $derived(hasRootRow ? 1 : 0);

  const treeRows = $derived.by((): TreeRow[] => {
    const rows: TreeRow[] = [];
    const walk = (directory: string, depth: number): void => {
      for (const entry of editor.directoryEntries[directory] ?? []) {
        rows.push({ entry, depth, note: "" });
        if (entry.isDirectory && editor.expandedDirectories.includes(entry.path)) {
          walk(entry.path, depth + 1);
        }
      }
      if (editor.truncatedDirectories.includes(directory)) {
        rows.push({ entry: null, depth, note: "More entries not shown" });
      }
    };
    if (
      editor.workspacePath !== null &&
      editor.expandedDirectories.includes(editor.workspacePath)
    ) {
      walk(editor.workspacePath, childDepth);
    }
    return rows;
  });

  /* Open documents the tree cannot show yet: untitled files
   * have no path, and before a directory is opened there is
   * no tree at all. A newly created file belongs in Files
   * from the moment it exists, not only after save-as. */
  const openDocuments = $derived(
    editor.docs.filter(
      (doc) => doc.path === null || editor.workspacePath === null,
    ),
  );

  function dirtyAt(path: string): boolean {
    /* The active document's dirty state is in its tab and the
     * status bar; the tree dot is for the other documents. */
    return editor.docs.some(
      (doc) => doc.path === path && doc.dirty && doc.id !== editor.stats?.id,
    );
  }

  /* ---- Files interactions: selection, context menu, inline
   * create/rename, drag and drop, keyboard. VS Code core
   * explorer behavior, against the backend file operations. */

  let menu = $state<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );
  let inlineEdit = $state<{
    mode: "create-file" | "create-folder" | "rename";
    parent: string;
    path: string;
    depth: number;
    value: string;
  } | null>(null);
  let dropTarget = $state<string | null>(null);
  let selectionAnchor = $state<string | null>(null);

  const visibleEntries = $derived.by((): DirectoryEntry[] => {
    const entries: DirectoryEntry[] = [];
    if (hasRootRow && editor.workspacePath !== null) {
      entries.push({
        name: editor.workspaceName,
        path: editor.workspacePath,
        isDirectory: true,
        isSymlink: false,
      });
    }
    for (const row of treeRows) if (row.entry) entries.push(row.entry);
    return entries;
  });

  const parentOf = (path: string): string => {
    const at = Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\"));
    return at === -1 ? "" : path.slice(0, at);
  };

  function selectOnly(path: string): void {
    editor.selectedPaths = [path];
    selectionAnchor = path;
  }

  function onRowClick(event: MouseEvent, entry: DirectoryEntry): void {
    if (event.ctrlKey || event.metaKey) {
      editor.selectedPaths = editor.selectedPaths.includes(entry.path)
        ? editor.selectedPaths.filter((path) => path !== entry.path)
        : [...editor.selectedPaths, entry.path];
      selectionAnchor = entry.path;
      return;
    }
    if (event.shiftKey && selectionAnchor) {
      const paths = visibleEntries.map((known) => known.path);
      const from = paths.indexOf(selectionAnchor);
      const to = paths.indexOf(entry.path);
      if (from !== -1 && to !== -1) {
        editor.selectedPaths = paths.slice(
          Math.min(from, to),
          Math.max(from, to) + 1,
        );
        return;
      }
    }
    selectOnly(entry.path);
    if (event.altKey && !entry.isDirectory) {
      void editor.openPathToSide(entry.path).then(focusEditor);
      return;
    }
    void editor.openEntry(entry).then(focusEditor);
  }

  function startCreate(parent: string, isDirectory: boolean, depth: number): void {
    inlineEdit = {
      mode: isDirectory ? "create-folder" : "create-file",
      parent,
      path: "",
      depth,
      value: "",
    };
  }

  function startRename(entry: DirectoryEntry, depth: number): void {
    inlineEdit = {
      mode: "rename",
      parent: parentOf(entry.path),
      path: entry.path,
      depth,
      value: entry.name,
    };
  }

  function commitInline(): void {
    const edit = inlineEdit;
    inlineEdit = null;
    if (!edit || !edit.value.trim()) return;
    if (edit.mode === "rename") {
      if (edit.value.trim() !== edit.path.split(/[\\/]/).pop()) {
        void editor.renameEntry(edit.path, edit.value.trim());
      }
    } else {
      void editor
        .createEntry(edit.parent, edit.value.trim(), edit.mode === "create-folder")
        .then(focusEditor);
    }
  }

  function entryMenu(
    event: MouseEvent,
    entry: DirectoryEntry,
    depth: number,
  ): void {
    event.preventDefault();
    event.stopPropagation();
    if (!editor.selectedPaths.includes(entry.path)) selectOnly(entry.path);
    const selected = editor.selectedPaths;
    const multi = selected.length > 1;
    const isRoot = entry.path === editor.workspacePath;
    const createParent = entry.isDirectory ? entry.path : parentOf(entry.path);
    const createDepth = entry.isDirectory ? depth + 1 : depth;
    const items: ContextMenuItem[] = [];
    if (!entry.isDirectory && !multi) {
      items.push(
        {
          label: "Open",
          icon: "open",
          action: () => void editor.openPath(entry.path).then(focusEditor),
        },
        {
          label: "Open to Side",
          icon: "split-right",
          action: () =>
            void editor.openPathToSide(entry.path).then(focusEditor),
        },
      );
      items.push({ label: "", separator: true });
    }
    if (entry.isDirectory) {
      items.push({
        label: "Find in Folder…",
        icon: "search",
        action: () =>
          void editor.openSearch(entry.path).then(focusSearchQuery),
      });
      items.push({ label: "", separator: true });
    }
    items.push(
      {
        label: "New File",
        icon: "new-file",
        action: () => startCreate(createParent, false, createDepth),
      },
      {
        label: "New Folder",
        icon: "new-folder",
        action: () => startCreate(createParent, true, createDepth),
      },
      { label: "", separator: true },
      {
        label: multi ? `Cut ${selected.length} items` : "Cut",
        icon: "cut",
        hint: "Ctrl+X",
        disabled: isRoot,
        action: () => editor.setFileClipboard(selected, true),
      },
      {
        label: multi ? `Copy ${selected.length} items` : "Copy",
        icon: "copy",
        hint: "Ctrl+C",
        disabled: isRoot,
        action: () => editor.setFileClipboard(selected, false),
      },
      {
        label: "Paste",
        icon: "paste",
        hint: "Ctrl+V",
        disabled: !editor.fileClipboard,
        action: () => void editor.pasteInto(createParent),
      },
      { label: "", separator: true },
      {
        label: "Copy Path",
        icon: "copy",
        disabled: multi,
        action: () => void editor.copyPath(entry.path, false),
      },
      {
        label: "Copy Relative Path",
        icon: "copy",
        disabled: multi || isRoot,
        action: () => void editor.copyPath(entry.path, true),
      },
      { label: "", separator: true },
    );
    if (!isRoot) {
      items.push(
        {
          label: "Rename",
          icon: "rename",
          hint: "F2",
          disabled: multi,
          action: () => startRename(entry, depth),
        },
        {
          label: multi ? `Delete ${selected.length} items` : "Delete",
          icon: "trash",
          hint: "Del",
          danger: true,
          action: () => void editor.requestDelete(selected),
        },
        { label: "", separator: true },
      );
    } else {
      items.push(
        {
          label: "Refresh",
          icon: "refresh",
          action: () => void editor.refreshTree(),
        },
        {
          label: "Collapse All",
          icon: "collapse",
          action: () => editor.collapseAll(),
        },
        { label: "", separator: true },
      );
    }
    if (editor.backendKind === "tauri") {
      items.push({
        label: "Reveal in File Manager",
        icon: "reveal",
        disabled: multi,
        action: () => void editor.revealEntry(entry.path),
      });
    }
    menu = { x: event.clientX, y: event.clientY, items };
  }

  function emptyMenu(event: MouseEvent): void {
    event.preventDefault();
    const root = editor.workspacePath;
    const items: ContextMenuItem[] = root !== null
      ? [
          {
            label: "Find in Folder…",
            icon: "search",
            action: () =>
              void editor.openSearch(root || null).then(focusSearchQuery),
          },
          { label: "", separator: true },
          {
            label: "New File",
            icon: "new-file",
            action: () => startCreate(root, false, childDepth),
          },
          {
            label: "New Folder",
            icon: "new-folder",
            action: () => startCreate(root, true, childDepth),
          },
          {
            label: "Paste",
            icon: "paste",
            hint: "Ctrl+V",
            disabled: !editor.fileClipboard,
            action: () => void editor.pasteInto(root),
          },
          { label: "", separator: true },
          {
            label: "Refresh",
            icon: "refresh",
            action: () => void editor.refreshTree(),
          },
          {
            label: "Collapse All",
            icon: "collapse",
            action: () => editor.collapseAll(),
          },
        ]
      : [
          {
            label: "Open Directory",
            icon: "open",
            action: () => void editor.openDirectory(),
          },
        ];
    menu = { x: event.clientX, y: event.clientY, items };
  }

  function openDocumentMenu(
    event: MouseEvent,
    doc: { id: number; path: string | null },
    groupId: number,
  ): void {
    event.preventDefault();
    event.stopPropagation();
    const items: ContextMenuItem[] = [
      {
        label: "Open",
        icon: "open",
        action: () =>
          void editor.activateTab(doc.id, groupId).then(focusEditor),
      },
    ];
    if (doc.path) {
      items.push(
        {
          label: "Open to Side",
          icon: "split-right",
          action: () =>
            void editor.openPathToSide(doc.path ?? "").then(focusEditor),
        },
        {
          label: "Copy Path",
          icon: "copy",
          action: () => void editor.copyPath(doc.path ?? "", false),
        },
        ...(editor.backendKind === "tauri"
          ? [
              {
                label: "Reveal in File Manager",
                icon: "reveal" as const,
                action: () => void editor.revealEntry(doc.path ?? ""),
              },
            ]
          : []),
      );
    }
    items.push(
      { label: "", separator: true },
      {
        label: "Close",
        icon: "close",
        action: () => void editor.closeDocument(doc.id, groupId),
      },
    );
    menu = { x: event.clientX, y: event.clientY, items };
  }

  function onDragStart(event: DragEvent, entry: DirectoryEntry): void {
    if (!editor.selectedPaths.includes(entry.path)) selectOnly(entry.path);
    const paths = editor.selectedPaths.filter(
      (path) => path !== editor.workspacePath,
    );
    event.dataTransfer?.setData(PALIM_PATHS_TYPE, JSON.stringify(paths));
    event.dataTransfer?.setData("text/plain", paths.join("\n"));
    if (event.dataTransfer) event.dataTransfer.effectAllowed = "copyMove";
  }

  function dragPaths(event: DragEvent): string[] {
    try {
      return JSON.parse(
        event.dataTransfer?.getData(PALIM_PATHS_TYPE) ?? "[]",
      ) as string[];
    } catch {
      return [];
    }
  }

  function onDragOver(event: DragEvent, directory: string): void {
    const types = event.dataTransfer?.types ?? [];
    if (!types.includes(PALIM_PATHS_TYPE) && !types.includes("Files")) return;
    event.preventDefault();
    if (event.dataTransfer) {
      event.dataTransfer.dropEffect = event.altKey ? "copy" : "move";
    }
    dropTarget = directory;
  }

  function onDrop(event: DragEvent, directory: string): void {
    event.preventDefault();
    event.stopPropagation();
    dropTarget = null;
    const paths = dragPaths(event);
    if (paths.length > 0) {
      const movable = paths.filter((path) => parentOf(path) !== directory || event.altKey);
      if (movable.length > 0) {
        void editor.transferEntries(movable, directory, event.altKey);
      }
      return;
    }
    if (event.dataTransfer && event.dataTransfer.items.length > 0) {
      void collectDroppedFiles(event.dataTransfer).then((dropped) =>
        editor.importDroppedFiles(directory, dropped),
      );
    }
  }

  function onTreeKeyDown(event: KeyboardEvent): void {
    if (inlineEdit) return;
    /* Tree keys are not editor keys: Ctrl+C/X/V here operate
     * on files, never on the document text. */
    const modKey = event.ctrlKey || event.metaKey;
    if (
      (modKey && ["a", "c", "x", "v"].includes(event.key.toLowerCase())) ||
      ["ArrowDown", "ArrowUp", "ArrowLeft", "ArrowRight", "Enter", "F2", "Delete"].includes(event.key)
    ) {
      event.stopPropagation();
    }
    const entries = visibleEntries;
    const current = editor.selectedPaths[editor.selectedPaths.length - 1];
    const index = entries.findIndex((entry) => entry.path === current);
    const entry = index >= 0 ? entries[index] : undefined;
    const mod = event.ctrlKey || event.metaKey;
    if (mod && event.key.toLowerCase() === "a") {
      event.preventDefault();
      editor.selectedPaths = entries
        .map((known) => known.path)
        .filter((path) => path !== editor.workspacePath);
    } else if (mod && event.key.toLowerCase() === "c" && editor.selectedPaths.length > 0) {
      event.preventDefault();
      editor.setFileClipboard(editor.selectedPaths, false);
    } else if (mod && event.key.toLowerCase() === "x" && editor.selectedPaths.length > 0) {
      event.preventDefault();
      editor.setFileClipboard(editor.selectedPaths, true);
    } else if (mod && event.key.toLowerCase() === "v" && editor.workspacePath !== null) {
      event.preventDefault();
      const target = entry?.isDirectory
        ? entry.path
        : entry
          ? parentOf(entry.path)
          : (editor.workspacePath ?? "");
      void editor.pasteInto(target);
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      const next =
        entries[
          Math.min(
            entries.length - 1,
            Math.max(0, index + (event.key === "ArrowDown" ? 1 : -1)),
          )
        ];
      if (next) {
        if (event.shiftKey && selectionAnchor) {
          const paths = entries.map((known) => known.path);
          const from = paths.indexOf(selectionAnchor);
          const to = paths.indexOf(next.path);
          editor.selectedPaths = paths.slice(
            Math.min(from, to),
            Math.max(from, to) + 1,
          );
        } else {
          selectOnly(next.path);
        }
        document
          .querySelector(`[data-tree-path="${CSS.escape(next.path)}"]`)
          ?.scrollIntoView({ block: "nearest" });
      }
    } else if (event.key === "ArrowRight" && entry?.isDirectory) {
      event.preventDefault();
      if (!editor.expandedDirectories.includes(entry.path)) {
        void editor.toggleDirectory(entry.path);
      }
    } else if (event.key === "ArrowLeft" && entry) {
      event.preventDefault();
      if (
        entry.isDirectory &&
        editor.expandedDirectories.includes(entry.path) &&
        entry.path !== editor.workspacePath
      ) {
        void editor.toggleDirectory(entry.path);
      } else {
        const parent = parentOf(entry.path);
        if (entries.some((known) => known.path === parent)) selectOnly(parent);
      }
    } else if (event.key === "Enter" && entry) {
      event.preventDefault();
      void editor.openEntry(entry).then(focusEditor);
    } else if (event.key === "F2" && entry && entry.path !== editor.workspacePath) {
      event.preventDefault();
      startRename(entry, 1);
    } else if (
      (event.key === "Delete" || (event.metaKey && event.key === "Backspace")) &&
      editor.selectedPaths.length > 0
    ) {
      event.preventDefault();
      void editor.requestDelete(
        editor.selectedPaths.filter((path) => path !== editor.workspacePath),
      );
    }
  }

  function focusInline(node: HTMLInputElement): void {
    node.focus();
    const dot = node.value.lastIndexOf(".");
    node.setSelectionRange(0, dot > 0 ? dot : node.value.length);
  }
</script>

<!-- Left card: Files, Search, Git, Database, Layers, or
     Settings. Bodies stay mounted while hidden so input
     values survive panel switches. -->
<aside
  class="card side-panel left-panel"
  style:width="{width}px"
  hidden={!editor.leftOpen}
>
  <div class="panel-head">
    <span>{PANEL_TITLES[editor.panel]}</span>
    {#if editor.panel === "files" && editor.workspacePath !== null}
      <div class="panel-actions">
        <button
          class="icon-btn small"
          title="New File"
          aria-label="New File"
          onclick={() => startCreate(editor.workspacePath ?? "", false, childDepth)}
        >
          <Icon name="new-file" />
        </button>
        <button
          class="icon-btn small"
          title="New Folder"
          aria-label="New Folder"
          onclick={() => startCreate(editor.workspacePath ?? "", true, childDepth)}
        >
          <Icon name="new-folder" />
        </button>
        <button
          class="icon-btn small"
          title="Refresh tree"
          aria-label="Refresh tree"
          onclick={() => void editor.refreshTree()}
        >
          <Icon name="refresh" />
        </button>
        <button
          class="icon-btn small"
          title="Collapse All"
          aria-label="Collapse All"
          onclick={() => editor.collapseAll()}
        >
          <Icon name="collapse" />
        </button>
      </div>
    {/if}
    <button
      class="icon-btn small"
      title="Hide panel"
      aria-label="Hide panel"
      onclick={() => editor.hideLeftPanel()}
    >
      <Icon name="close" />
    </button>
  </div>

  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <section
    class="panel-body files-body"
    hidden={editor.panel !== "files"}
    oncontextmenu={emptyMenu}
    ondragover={(event) => {
      if (editor.workspacePath !== null) onDragOver(event, editor.workspacePath);
    }}
    ondrop={(event) => {
      if (editor.workspacePath !== null) onDrop(event, editor.workspacePath);
    }}
    ondragleave={() => (dropTarget = null)}
  >
    {#if openDocuments.length > 0}
      <div class="tree-section">Open editors</div>
      <div class="tree open-documents">
        {#each editor.groupOrder as groupId, groupIndex (groupId)}
          {@const group = editor.groupById(groupId)}
          {@const groupDocs = openDocuments.filter((doc) =>
            group?.tabIds.includes(doc.id),
          )}
          {#if editor.groups.length > 1 && groupDocs.length > 0}
            <div class="tree-section tree-subsection">
              Group {groupIndex + 1}
            </div>
          {/if}
          {#each groupDocs as doc (doc.id)}
          <button
            type="button"
            class="tree-row"
            class:selected={editor.activeGroupId === groupId &&
              group?.activeId === doc.id}
            title={doc.path ?? doc.name}
            onclick={() =>
              void editor.activateTab(doc.id, groupId).then(focusEditor)}
            oncontextmenu={(event) => openDocumentMenu(event, doc, groupId)}
          >
            <span class="twisty"></span>
            <Icon
              name={doc.kind === "image" ? "image" : "file"}
              class="node-icon {doc.kind === 'image'
                ? 'kind-image'
                : fileIconClass(doc.name)}"
            />
            <span class="tree-name">{doc.name}</span>
            {#if doc.dirty}<span class="dirty-dot" title="Unsaved"></span>{/if}
          </button>
          {/each}
        {/each}
      </div>
    {/if}
    {#if editor.workspacePath !== null}
      {@const root = editor.workspacePath}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        class="tree"
        role="tree"
        tabindex="0"
        aria-label="Files"
        onkeydown={onTreeKeyDown}
      >
        {#if hasRootRow}
        <button
          type="button"
          class="tree-row tree-root"
          class:selected={editor.selectedPaths.includes(root)}
          class:drop-target={dropTarget === root}
          data-tree-path={root}
          data-tree-dir="true"
          title={root}
          onclick={(event) =>
            onRowClick(event, {
              name: editor.workspaceName,
              path: root,
              isDirectory: true,
              isSymlink: false,
            })}
          oncontextmenu={(event) =>
            entryMenu(
              event,
              {
                name: editor.workspaceName,
                path: root,
                isDirectory: true,
                isSymlink: false,
              },
              0,
            )}
          ondragover={(event) => onDragOver(event, root)}
          ondrop={(event) => onDrop(event, root)}
        >
          <span
            class="twisty chevron"
            class:expanded={editor.expandedDirectories.includes(root)}
          ></span>
          <span class="tree-name">{editor.workspaceName}</span>
        </button>
        {/if}
        {#if inlineEdit && inlineEdit.parent === root && inlineEdit.mode !== "rename"}
          <div
            class="tree-row"
            style:padding-left="{8 + inlineEdit.depth * 12}px"
            style:--depth={inlineEdit.depth}
          >
            <span class="twisty"></span>
            <Icon
              name={inlineEdit.mode === "create-folder" ? "folder" : "file"}
              class="node-icon {inlineEdit.mode === 'create-folder' ? 'dir' : 'kind-file'}"
            />
            <input
              class="tree-input"
              aria-label={inlineEdit.mode === "create-folder" ? "New folder name" : "New file name"}
              bind:value={inlineEdit.value}
              use:focusInline
              onkeydown={(event) => {
                if (event.key === "Enter") commitInline();
                else if (event.key === "Escape") inlineEdit = null;
                event.stopPropagation();
              }}
              onblur={commitInline}
            />
          </div>
        {/if}
        {#each treeRows as row (row.entry?.path ?? row.note + row.depth)}
          {#if row.entry}
            {@const entry = row.entry}
            {#if inlineEdit?.mode === "rename" && inlineEdit.path === entry.path}
              <div
                class="tree-row"
                style:padding-left="{8 + row.depth * 12}px" style:--depth={row.depth}
              >
                <span class="twisty"></span>
                <Icon
                  name={entry.isDirectory ? "folder" : "file"}
                  class="node-icon {entry.isDirectory ? 'dir' : fileIconClass(entry.name)}"
                />
                <input
                  class="tree-input"
                  aria-label="Rename"
                  bind:value={inlineEdit.value}
                  use:focusInline
                  onkeydown={(event) => {
                    if (event.key === "Enter") commitInline();
                    else if (event.key === "Escape") inlineEdit = null;
                    event.stopPropagation();
                  }}
                  onblur={commitInline}
                />
              </div>
            {:else}
              <button
                type="button"
                class="tree-row"
                class:selected={editor.selectedPaths.includes(entry.path) ||
                  (editor.selectedPaths.length === 0 &&
                    editor.stats?.path === entry.path)}
                class:cut={editor.fileClipboard?.cut &&
                  editor.fileClipboard.paths.includes(entry.path)}
                class:drop-target={dropTarget === entry.path}
                data-tree-path={entry.path}
                data-tree-dir={entry.isDirectory ? "true" : "false"}
                draggable="true"
                style:padding-left="{8 + row.depth * 12}px" style:--depth={row.depth}
                title={entry.isSymlink ? `${entry.path} (symlink)` : entry.path}
                onclick={(event) => onRowClick(event, entry)}
                oncontextmenu={(event) => entryMenu(event, entry, row.depth)}
                ondragstart={(event) => onDragStart(event, entry)}
                ondragover={(event) => {
                  if (entry.isDirectory) onDragOver(event, entry.path);
                }}
                ondrop={(event) => {
                  if (entry.isDirectory) onDrop(event, entry.path);
                }}
              >
                <span
                  class="twisty"
                  class:chevron={entry.isDirectory}
                  class:expanded={entry.isDirectory &&
                    editor.expandedDirectories.includes(entry.path)}
                ></span>
                <Icon
                  name={entry.isDirectory
                    ? "folder"
                    : imageMimeForName(entry.name)
                      ? "image"
                      : "file"}
                  class="node-icon {entry.isDirectory
                    ? editor.expandedDirectories.includes(entry.path)
                      ? 'dir open'
                      : 'dir'
                    : imageMimeForName(entry.name)
                      ? 'kind-image'
                      : fileIconClass(entry.name)}"
                />
                <span class="tree-name">{entry.name}</span>
                {#if entry.isSymlink}<span class="tree-symlink">↗</span>{/if}
                {#if dirtyAt(entry.path)}<span class="dirty-dot" title="Unsaved"></span>{/if}
              </button>
            {/if}
            {#if inlineEdit && inlineEdit.mode !== "rename" && inlineEdit.parent === entry.path}
              <div
                class="tree-row"
                style:padding-left="{8 + (row.depth + 1) * 12}px" style:--depth={row.depth + 1}
              >
                <span class="twisty"></span>
                <Icon
                  name={inlineEdit.mode === "create-folder" ? "folder" : "file"}
                  class="node-icon {inlineEdit.mode === 'create-folder' ? 'dir' : 'kind-file'}"
                />
                <input
                  class="tree-input"
                  aria-label={inlineEdit.mode === "create-folder" ? "New folder name" : "New file name"}
                  bind:value={inlineEdit.value}
                  use:focusInline
                  onkeydown={(event) => {
                    if (event.key === "Enter") commitInline();
                    else if (event.key === "Escape") inlineEdit = null;
                    event.stopPropagation();
                  }}
                  onblur={commitInline}
                />
              </div>
            {/if}
          {:else}
            <div
              class="tree-row tree-note"
              style:padding-left="{8 + row.depth * 12}px" style:--depth={row.depth}
            >
              <span>{row.note}</span>
            </div>
          {/if}
        {/each}
      </div>
    {:else if openDocuments.length === 0}
      <!-- A short label, as in VS Code: opening a directory
           lives in the File menu and the palette, so the empty
           panel does not repeat it as a button. -->
      <div class="tree-section tree-empty">No folder opened</div>
    {/if}
  </section>

  <section
    class="panel-body search-body"
    hidden={editor.panel !== "search"}
  >
    <SearchPanel />
  </section>

  <section class="panel-body git-body" hidden={editor.panel !== "git"}>
    <GitPanel />
  </section>

  <section class="panel-body" hidden={editor.panel !== "database"}>
    <DatabasePanel />
  </section>

  <section class="panel-body" hidden={editor.panel !== "review"}>
    <ReviewPanel />
  </section>

  <section class="panel-body" hidden={editor.panel !== "plugins"}>
    <PluginsPanel />
  </section>

  <section class="panel-body" hidden={editor.panel !== "layers"}>
    <!-- History as strata, with the real step counts behind
         undo and redo. -->
    <div class="strata">
      {#if !editor.stats}
        <div class="stratum empty">no document</div>
      {:else if editor.isImage}
        <div class="stratum empty">read-only image</div>
      {:else}
        <div
          class="stratum"
          class:mid={editor.stats.undoDepth > 0}
          class:empty={editor.stats.undoDepth === 0}
        >
          {editor.stats.undoDepth} undo step{editor.stats.undoDepth === 1
            ? ""
            : "s"}
        </div>
        <div
          class="stratum low"
          class:empty={editor.stats.redoDepth === 0}
        >
          {editor.stats.redoDepth} redo step{editor.stats.redoDepth === 1
            ? ""
            : "s"}
        </div>
      {/if}
    </div>
  </section>

  <section class="panel-body" hidden={editor.panel !== "settings"}>
    <SettingsPanel />
  </section>
</aside>

{#if menu}
  <ContextMenu
    x={menu.x}
    y={menu.y}
    items={menu.items}
    onclose={() => (menu = null)}
  />
{/if}
