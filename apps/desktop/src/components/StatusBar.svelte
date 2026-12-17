<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { formatKeys } from "@palim/keybindings";
  import { isSettingsPath } from "@palim/settings";
  import { editor } from "@/state/editor.svelte";

  /* Saved state, stated only as far as it is true: an untitled
   * document has never been saved, and the preview holds text
   * in memory only. */
  const savedLabel = $derived.by((): string => {
    const stats = editor.stats;
    if (!stats) return "";
    if (editor.backendKind === "memory") {
      /* Preview settings persist in browser storage; other
       * documents live in memory only. */
      if (stats.path && isSettingsPath(stats.path)) {
        return stats.dirty ? "unsaved, stored in browser" : "stored in browser";
      }
      return stats.dirty ? "unsaved, in memory" : "in memory only";
    }
    if (stats.dirty) {
      return stats.journaled ? "unsaved, journaled" : "unsaved";
    }
    if (!stats.path) return "not saved yet";
    return stats.exists ? "saved" : "not created yet";
  });
</script>

<!-- The one place that reports state: mode, saved state, message,
     cursor, encoding, line ending, line count. Each datum once. -->
<footer class="statusbar">
  {#if editor.stats && !editor.isImage}
    <span class="status-mode">{editor.mode.toUpperCase()}</span>
  {/if}
  {#if editor.pendingKeys}
    <span class="status-pending"><kbd>{formatKeys(editor.pendingKeys)}</kbd></span>
  {/if}
  <span class="status-group">
    {#if editor.stats && !editor.isImage}
      <span class="status-item">{savedLabel}</span>
      {#if editor.stats.recoveredTransactions > 0}
        <span class="status-item warn">
          recovered {editor.stats.recoveredTransactions}
        </span>
      {/if}
      {#if editor.stats.tornTail}
        <span class="status-item warn">torn journal tail ignored</span>
      {/if}
      {#if editor.stats.recoveryConflict}
        <span class="status-item warn">
          journal did not match file, not recovered
        </span>
      {/if}
    {:else if editor.backendKind === "memory"}
      <span class="status-item warn">web preview, not durable</span>
    {/if}
  </span>
  <span class="status-message" title={editor.message}>{editor.message}</span>
  <span class="status-spacer"></span>
  {#if editor.stats && !editor.isImage}
    <span class="status-group">
      <span class="status-item" title="Character column">
        Ln {editor.cursor.line + 1}, Col {editor.cursor.column + 1}
      </span>
      <button
        class="status-item status-btn"
        class:warn={editor.stats.decodeErrors ||
          editor.stats.detection.startsWith("detected, may be wrong")}
        title="Encoding ({editor.stats.detection}). Click to reopen or convert."
        onclick={() =>
          (editor.encodingMenu =
            editor.encodingMenu === "encoding" ? null : "encoding")}
      >
        {editor.stats.encoding}{editor.stats.detection.startsWith(
          "detected, may be wrong",
        )
          ? " ?"
          : ""}
      </button>
      <button
        class="status-item status-btn"
        title="Line ending. Click to convert."
        onclick={() =>
          (editor.encodingMenu = editor.encodingMenu === "eol" ? null : "eol")}
      >
        {editor.stats.lineEnding}
      </button>
      {#if editor.followTail}
        <span class="status-item">following tail</span>
      {/if}
      {#if editor.lspStatus}
        <span
          class="status-item"
          class:warn={editor.lspStatus.state === "unavailable"}
          title={editor.lspStatus.message || editor.lspStatus.server}
        >
          {editor.lspStatus.state === "ready"
            ? editor.lspStatus.server
            : editor.lspStatus.state === "starting"
              ? `${editor.lspStatus.server} starting`
              : `${editor.lspStatus.server} unavailable`}
        </span>
      {/if}
      <span class="status-item">
        {#if editor.filterTotal !== null}
          {editor.filterTotal.toLocaleString()} of {editor.stats.lines.toLocaleString()} lines
        {:else}
          {editor.stats.lines.toLocaleString()} lines
        {/if}
      </span>
    </span>
  {/if}
</footer>
