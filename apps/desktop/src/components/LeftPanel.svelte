<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import SettingsPanel from "@/components/SettingsPanel.svelte";
  import {
    FIND_QUERY_ID,
    FIND_REPLACEMENT_ID,
    PATH_INPUT_ID,
    focusEditor,
  } from "@/lib/dom";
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

  let path = $state("");
  let query = $state("");
  let replacement = $state("");

  function openPath(): void {
    const trimmed = path.trim();
    if (!trimmed) return;
    void editor.openPath(trimmed).then(focusEditor);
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
    <div class="file-actions">
      <button
        class="text-btn"
        onclick={() => void editor.newDocument().then(focusEditor)}
      >
        <Icon name="plus" /> New file
      </button>
      <button
        class="text-btn"
        onclick={() => void editor.openFile().then(focusEditor)}
      >
        <Icon name="open" /> Open file
      </button>
    </div>
    <div class="open-box">
      <input
        id={PATH_INPUT_ID}
        class="field-input"
        type="text"
        placeholder="Open file by path"
        spellcheck="false"
        aria-label="File path"
        bind:value={path}
        onkeydown={(event) => {
          if (event.key === "Enter") openPath();
          if (event.key === "Escape") focusEditor();
        }}
      />
      <button class="text-btn" onclick={openPath}>Open</button>
    </div>
    <div class="tree">
      <div class="tree-row">
        <span class="twisty">▾</span>
        <Icon name="folder" class="node-icon dir" />
        <span>palim</span>
      </div>
      {#if editor.docs.length > 0}
        {#each editor.docs as doc (doc.id)}
          <button
            type="button"
            class="tree-row"
            class:selected={Boolean(editor.stats && editor.stats.id === doc.id)}
            style:padding-left="20px"
            onclick={() => void editor.activateTab(doc.id).then(focusEditor)}
          >
            <span class="twisty"></span>
            <Icon name="file" class="node-icon file" />
            <span>{doc.name}</span>
            {#if doc.dirty}<span class="dirty-dot"></span>{/if}
          </button>
        {/each}
      {:else}
        <div class="tree-row" style:padding-left="20px">
          <span class="twisty"></span>
          <Icon name="file" class="node-icon file" />
          <span>No document open</span>
        </div>
      {/if}
    </div>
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
    <!-- History as strata: newest layer on top. -->
    <div class="strata">
      {#if !editor.stats}
        <div class="stratum empty">no document</div>
      {:else}
        <div class="stratum top">current sheet</div>
        <div class="stratum" class:mid={editor.stats.canUndo} class:empty={!editor.stats.canUndo}>
          {editor.stats.canUndo ? "undo history" : "undo history empty"}
        </div>
        <div class="stratum low">original</div>
      {/if}
    </div>
  </section>

  <section class="panel-body" hidden={editor.panel !== "settings"}>
    <SettingsPanel />
  </section>
</aside>
