<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import SettingsPanel from "@/components/SettingsPanel.svelte";
  import type { DirectoryEntry } from "@palim/editor-core";
  import { FIND_QUERY_ID, FIND_REPLACEMENT_ID, focusEditor } from "@/lib/dom";
  import { charLength } from "@/lib/format";
  import { editor } from "@/state/editor.svelte";
  import type { PanelId } from "@/state/editor.svelte";

  let { width }: { width: number } = $props();

  const PANEL_TITLES: Record<PanelId, string> = {
    files: "Files",
    find: "Find",
    layers: "Layers",
    settings: "Settings",
  };

  let query = $state("");
  let replacement = $state("");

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

  function dirtyAt(path: string): boolean {
    /* The active document's dirty state is in its tab and the
     * status bar; the tree dot is for the other documents. */
    return editor.docs.some(
      (doc) => doc.path === path && doc.dirty && doc.id !== editor.stats?.id,
    );
  }
</script>

<!-- Left card: Files, Find, Layers, or Settings. Bodies stay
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
                name={entry.isDirectory ? "folder" : "file"}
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
    {:else}
      <div class="tree-empty">
        <p>No directory open.</p>
        <button
          class="text-btn"
          onclick={() => void editor.openDirectory().then(focusEditor)}
        >
          Open Directory
        </button>
      </div>
    {/if}
  </section>

  <section class="panel-body" hidden={editor.panel !== "find"}>
    <div class="search-row">
      <input
        id={FIND_QUERY_ID}
        class="field-input"
        type="text"
        placeholder="Find in file"
        spellcheck="false"
        aria-label="Find in file"
        bind:value={query}
        oninput={() => {
          if (query !== editor.matchQuery) editor.clearFindResults();
        }}
        onkeydown={(event) => {
          if (event.key === "Enter") void editor.runFind(query);
          if (event.key === "Escape") focusEditor();
        }}
      />
    </div>
    <div class="search-row replace-row">
      <input
        id={FIND_REPLACEMENT_ID}
        class="field-input"
        type="text"
        placeholder="Replace with"
        spellcheck="false"
        aria-label="Replace with"
        bind:value={replacement}
        onkeydown={(event) => {
          if (event.key === "Enter") void editor.replaceAll(query, replacement);
          if (event.key === "Escape") focusEditor();
        }}
      />
      <button
        class="text-btn"
        disabled={!editor.stats || !query}
        onclick={() => void editor.replaceAll(query, replacement)}
      >
        Replace all
      </button>
    </div>
    {#if editor.findSummary}
      <div class="panel-note">{editor.findSummary}</div>
    {/if}
    <div class="result-list">
      {#each editor.findResults as result (result.line + "-" + result.column)}
        {@const chars = Array.from(result.text)}
        {@const queryLength = charLength(editor.matchQuery)}
        <button
          type="button"
          class="result-row"
          title={result.text}
          onclick={() =>
            void editor.goTo(result.line, result.column).then(focusEditor)}
        >
          <span class="where">{result.line + 1}:{result.column + 1}</span>
          <span class="preview">
            {chars.slice(0, result.column).join("")}<mark
              >{chars.slice(result.column, result.column + queryLength).join("")}</mark
            >{chars.slice(result.column + queryLength).join("")}
          </span>
        </button>
      {/each}
    </div>
  </section>

  <section class="panel-body" hidden={editor.panel !== "layers"}>
    <!-- History as strata, with the real step counts behind
         undo and redo. -->
    <div class="strata">
      {#if !editor.stats}
        <div class="stratum empty">no document</div>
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
