<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { formatKeys } from "@palim/keybindings";
  import { editor } from "@/state/editor.svelte";

  /* Saved state, stated only as far as it is true: an untitled
   * document has never been saved, and the preview holds text
   * in memory only. */
  const savedLabel = $derived.by((): string => {
    const stats = editor.stats;
    if (!stats) return "";
    if (stats.dirty) {
      if (editor.backendKind === "memory") return "● unsaved, in memory";
      return stats.path ? "● unsaved, journaled" : "● unsaved";
    }
    if (editor.backendKind === "memory") return "in memory only";
    return stats.path ? "saved" : "not saved yet";
  });
</script>

<!-- The one place that reports state: mode, saved state, message,
     cursor, encoding, line ending, line count. Each datum once. -->
<footer class="statusbar">
  <span class="status-mode">{editor.mode.toUpperCase()}</span>
  {#if editor.pendingKeys}
    <span class="status-pending"><kbd>{formatKeys(editor.pendingKeys)}</kbd></span>
  {/if}
  <span class="status-group">
    {#if editor.stats}
      <span class="status-item">{savedLabel}</span>
      {#if editor.stats.recoveredTransactions > 0}
        <span class="status-item warn">
          recovered {editor.stats.recoveredTransactions}{editor.stats.tornTail
            ? " (torn tail ignored)"
            : ""}
        </span>
      {/if}
    {:else if editor.backendKind === "memory"}
      <span class="status-item warn">web preview, not durable</span>
    {/if}
  </span>
  <span class="status-message">{editor.message}</span>
  <span class="status-spacer"></span>
  {#if editor.stats}
    <span class="status-group">
      <span class="status-item">
        Ln {editor.cursor.line + 1}, Col {editor.cursor.column + 1}
      </span>
      <button
        class="status-item status-btn"
        class:warn={editor.stats.decodeErrors}
        title="Encoding. Click to reopen or convert.{editor.stats.decodeErrors
          ? ' Invalid sequences were replaced on open.'
          : ''}"
        onclick={() =>
          (editor.encodingMenu =
            editor.encodingMenu === "encoding" ? null : "encoding")}
      >
        {editor.stats.encoding}
      </button>
      <button
        class="status-item status-btn"
        title="Line ending. Click to convert."
        onclick={() =>
          (editor.encodingMenu = editor.encodingMenu === "eol" ? null : "eol")}
      >
        {editor.stats.lineEnding}
      </button>
      <span class="status-item">{editor.stats.lines.toLocaleString()} lines</span>
    </span>
  {/if}
</footer>
