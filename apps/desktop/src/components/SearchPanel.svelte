<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { imageMimeForName } from "@palim/editor-core";
  import type { FolderMatch } from "@palim/editor-core";
  import { focusEditor, SEARCH_QUERY_ID } from "@/lib/dom";
  import { fileIconClass } from "@/lib/file-icons";
  import { editor } from "@/state/editor.svelte";

  /* Search in folder: literal query, case and whole-word
   * toggles, results grouped by file. The search itself runs
   * in the backend (Rust on the desktop); this panel renders
   * the capped matches and the true totals. */

  interface FileGroup {
    path: string;
    relativePath: string;
    name: string;
    directory: string;
    matches: FolderMatch[];
  }

  const groups = $derived.by((): FileGroup[] => {
    const byPath = new Map<string, FileGroup>();
    for (const match of editor.searchResult?.matches ?? []) {
      let group = byPath.get(match.path);
      if (!group) {
        const slash = match.relativePath.lastIndexOf("/");
        group = {
          path: match.path,
          relativePath: match.relativePath,
          name:
            slash === -1
              ? match.relativePath
              : match.relativePath.slice(slash + 1),
          directory: slash === -1 ? "" : match.relativePath.slice(0, slash),
          matches: [],
        };
        byPath.set(match.path, group);
      }
      group.matches.push(match);
    }
    return [...byPath.values()];
  });

  let collapsed = $state<string[]>([]);

  function toggleGroup(path: string): void {
    collapsed = collapsed.includes(path)
      ? collapsed.filter((known) => known !== path)
      : [...collapsed, path];
  }

  function relativeScope(path: string): string {
    if (
      editor.workspacePath &&
      (path.startsWith(`${editor.workspacePath}/`) ||
        path.startsWith(`${editor.workspacePath}\\`))
    ) {
      return path.slice(editor.workspacePath.length + 1);
    }
    return path;
  }

  /* Scope choices: the whole workspace, every subfolder, and
   * the current scope even before the walk lists it. */
  const scopeOptions = $derived.by((): string[] => {
    const options = [...editor.searchScopeOptions];
    if (editor.searchScope && !options.includes(editor.searchScope)) {
      options.unshift(editor.searchScope);
    }
    return options;
  });

  const summary = $derived.by((): string => {
    if (editor.searchBusy && !editor.searchResult) return "Searching…";
    const result = editor.searchResult;
    if (!result || !editor.searchQuery) return "";
    if (result.total === 0) return "No results";
    let text = `${result.total} result${result.total === 1 ? "" : "s"} in ${result.files} file${result.files === 1 ? "" : "s"}`;
    if (result.truncated) {
      text += ` · showing ${result.matches.length}`;
    }
    if (result.skippedFiles > 0) {
      text += ` · ${result.skippedFiles} skipped`;
    }
    if (editor.searchBusy) text += " · searching…";
    return text;
  });

  function previewParts(match: FolderMatch): {
    before: string;
    hit: string;
    after: string;
  } {
    const chars = Array.from(match.preview);
    const length = Array.from(editor.searchQuery).length;
    return {
      before: chars.slice(0, match.previewColumn).join(""),
      hit: chars
        .slice(match.previewColumn, match.previewColumn + length)
        .join(""),
      after: chars.slice(match.previewColumn + length).join(""),
    };
  }

  function onResultsKeyDown(event: KeyboardEvent): void {
    if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
    const rows = [
      ...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>(
        "[data-search-row]",
      ),
    ];
    const at = rows.indexOf(document.activeElement as HTMLElement);
    if (at === -1) return;
    event.preventDefault();
    rows[
      Math.min(
        rows.length - 1,
        Math.max(0, at + (event.key === "ArrowDown" ? 1 : -1)),
      )
    ]?.focus();
  }
</script>

<div class="search-panel">
  {#if editor.workspacePath === null && !editor.searchScope}
    <div class="tree-section tree-empty">No folder opened</div>
  {:else}
    <div class="search-controls">
      <input
        id={SEARCH_QUERY_ID}
        class="field-input search-input"
        type="text"
        placeholder="Search"
        spellcheck="false"
        aria-label="Search in folder"
        bind:value={editor.searchQuery}
        oninput={() => editor.scheduleFolderSearch()}
        onkeydown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            void editor.runFolderSearch();
          } else if (event.key === "Escape") {
            event.preventDefault();
            focusEditor();
          }
          event.stopPropagation();
        }}
      />
      <button
        type="button"
        class="search-toggle"
        class:active={editor.searchCaseSensitive}
        aria-pressed={editor.searchCaseSensitive}
        aria-label="Match case"
        title="Match case"
        onclick={() => editor.toggleSearchCase()}
      >
        Aa
      </button>
      <button
        type="button"
        class="search-toggle"
        class:active={editor.searchWholeWord}
        aria-pressed={editor.searchWholeWord}
        aria-label="Match whole word"
        title="Match whole word"
        onclick={() => editor.toggleSearchWholeWord()}
      >
        <span class="whole-word">ab</span>
      </button>
    </div>
    <div class="search-scope">
      <label class="search-scope-label" for="palim-search-scope">in</label>
      <select
        id="palim-search-scope"
        class="search-scope-select"
        aria-label="Search scope"
        title={editor.searchScope ?? editor.workspacePath ?? ""}
        value={editor.searchScope ?? ""}
        onchange={(event) =>
          editor.setSearchScope(event.currentTarget.value || null)}
      >
        <option value="">
          {editor.workspaceName || "Whole folder"}
        </option>
        {#each scopeOptions as path (path)}
          <option value={path}>{relativeScope(path)}</option>
        {/each}
      </select>
    </div>
    {#if summary}
      <div class="search-summary" role="status">{summary}</div>
    {/if}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="search-results" onkeydown={onResultsKeyDown}>
      {#each groups as group (group.path)}
        <button
          type="button"
          class="search-file"
          data-search-row
          title={group.path}
          onclick={() => toggleGroup(group.path)}
        >
          <span
            class="twisty chevron"
            class:expanded={!collapsed.includes(group.path)}
          ></span>
          <Icon
            name={imageMimeForName(group.name) ? "image" : "file"}
            class="node-icon {imageMimeForName(group.name)
              ? 'kind-image'
              : fileIconClass(group.name)}"
          />
          <span class="search-file-name">{group.name}</span>
          {#if group.directory}
            <span class="search-file-dir">{group.directory}</span>
          {/if}
          <span class="search-count">{group.matches.length}</span>
        </button>
        {#if !collapsed.includes(group.path)}
          {#each group.matches as match (match.line + ":" + match.column)}
            {@const parts = previewParts(match)}
            <button
              type="button"
              class="search-match"
              data-search-row
              title="{group.relativePath}:{match.line + 1}"
              onclick={() =>
                void editor.openSearchMatch(match).then(focusEditor)}
            >
              <span class="search-preview"
                >{parts.before}<mark>{parts.hit}</mark>{parts.after}</span
              >
              <span class="search-line">{match.line + 1}</span>
            </button>
          {/each}
        {/if}
      {/each}
    </div>
  {/if}
</div>
