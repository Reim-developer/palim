<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import SettingsPanel from "@/components/SettingsPanel.svelte";
  import { imageMimeForName } from "@palim/editor-core";
  import type { DirectoryEntry } from "@palim/editor-core";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import type { PanelId } from "@/state/editor.svelte";

  let { width }: { width: number } = $props();

  const PANEL_TITLES: Record<PanelId, string> = {
    files: "Files",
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
      editor.workspacePath &&
      editor.expandedDirectories.includes(editor.workspacePath)
    ) {
      walk(editor.workspacePath, 1);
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
</script>

<!-- Left card: Files, Layers, or Settings. Bodies stay
     mounted while hidden so input values survive panel switches. -->
<aside
  class="card side-panel left-panel"
  style:width="{width}px"
  hidden={!editor.leftOpen}
>
  <div class="panel-head">
    <span>{PANEL_TITLES[editor.panel]}</span>
    {#if editor.panel === "files" && editor.workspacePath}
      <button
        class="icon-btn small"
        title="Refresh tree"
        aria-label="Refresh tree"
        onclick={() => void editor.refreshTree()}
      >
        <Icon name="refresh" />
      </button>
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

  <section class="panel-body" hidden={editor.panel !== "files"}>
    {#if openDocuments.length > 0}
      <div class="tree open-documents">
        {#each openDocuments as doc (doc.id)}
          <button
            type="button"
            class="tree-row"
            class:selected={editor.stats?.id === doc.id}
            title={doc.path ?? doc.name}
            onclick={() => void editor.activateTab(doc.id).then(focusEditor)}
          >
            <span class="twisty"></span>
            <Icon
              name={doc.kind === "image" ? "image" : "file"}
              class="node-icon file"
            />
            <span>{doc.name}</span>
            {#if doc.dirty}<span class="dirty-dot" title="Unsaved"></span>{/if}
          </button>
        {/each}
      </div>
    {/if}
    {#if editor.workspacePath}
      <div class="tree">
        <button
          type="button"
          class="tree-row"
          title={editor.workspacePath}
          onclick={() =>
            void editor.toggleDirectory(editor.workspacePath ?? "")}
        >
          <span class="twisty">
            {editor.expandedDirectories.includes(editor.workspacePath)
              ? "▾"
              : "▸"}
          </span>
          <Icon name="folder" class="node-icon dir" />
          <span>{editor.workspaceName}</span>
        </button>
        {#if editor.expandedDirectories.includes(editor.workspacePath) && (editor.directoryEntries[editor.workspacePath]?.length ?? 0) === 0}
          <div class="tree-row tree-note" style:padding-left="21px">
            <span>Empty folder</span>
          </div>
        {/if}
        {#each treeRows as row (row.entry?.path ?? row.note + row.depth)}
          {#if row.entry}
            {@const entry = row.entry}
            <button
              type="button"
              class="tree-row"
              class:selected={editor.stats?.path === entry.path}
              style:padding-left="{7 + row.depth * 14}px"
              title={entry.isSymlink ? `${entry.path} (symlink)` : entry.path}
              onclick={() => void editor.openEntry(entry).then(focusEditor)}
            >
              <span class="twisty">
                {entry.isDirectory
                  ? editor.expandedDirectories.includes(entry.path)
                    ? "▾"
                    : "▸"
                  : ""}
              </span>
              <Icon
                name={entry.isDirectory
                  ? "folder"
                  : imageMimeForName(entry.name)
                    ? "image"
                    : "file"}
                class="node-icon {entry.isDirectory ? 'dir' : 'file'}"
              />
              <span>{entry.name}</span>
              {#if dirtyAt(entry.path)}<span class="dirty-dot" title="Unsaved"></span>{/if}
            </button>
          {:else}
            <div
              class="tree-row tree-note"
              style:padding-left="{7 + row.depth * 14}px"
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
      <p class="tree-empty">No folder opened</p>
    {/if}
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
