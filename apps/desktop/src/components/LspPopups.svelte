<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { focusEditor } from "@/lib/dom";
  import { locationFileName, signatureSegments } from "@/lib/lsp";
  import { editor } from "@/state/editor.svelte";
  import { signatureDocumentation } from "@/state/lsp.svelte";
  import type { PaneView } from "@/state/pane.svelte";

  /* Rename prompt, references, code actions, and signature
   * help for one pane, anchored under the cursor line like
   * hover and completion. Keyboard navigation lives in the
   * keyboard dispatcher; rows are also clickable. */

  let {
    pane,
    anchor,
  }: { pane: PaneView; anchor: { top: number; left: number } } = $props();

  let renameInput: HTMLInputElement | undefined = $state(undefined);

  $effect(() => {
    if (pane.rename) {
      renameInput?.focus();
      renameInput?.select();
    }
  });

  /** Visible window of a list, following the selected row. */
  function windowStart(index: number, count: number): number {
    return Math.min(Math.max(0, index - 5), Math.max(0, count - 12));
  }

  function onRenameKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      event.preventDefault();
      void editor.lsp.confirmRename().then(focusEditor);
    } else if (event.key === "Escape") {
      event.preventDefault();
      editor.lsp.closeRename();
      focusEditor();
    }
  }
</script>

{#if pane.rename}
  <div
    class="completion-popup rename-popup"
    style:top="{anchor.top}px"
    style:left="{anchor.left}px"
  >
    <input
      bind:this={renameInput}
      class="field-input rename-input"
      type="text"
      spellcheck="false"
      aria-label="New name"
      bind:value={pane.rename.name}
      onkeydown={onRenameKey}
    />
  </div>
{:else if pane.references}
  {@const start = windowStart(pane.references.index, pane.references.items.length)}
  <div
    class="completion-popup"
    role="listbox"
    aria-label="References"
    style:top="{anchor.top}px"
    style:left="{anchor.left}px"
  >
    {#each pane.references.items.slice(start, start + 12) as location, offset}
      {@const index = start + offset}
      <button
        type="button"
        class="completion-row"
        class:selected={index === pane.references.index}
        role="option"
        aria-selected={index === pane.references.index}
        title={location.path}
        onmousedown={(event) => {
          event.preventDefault();
          void editor.lsp.openReference(index).then(focusEditor);
        }}
      >
        <span class="completion-label">
          {locationFileName(location.path)}:{location.line + 1}
        </span>
        {#if location.preview}
          <span class="completion-detail">{location.preview}</span>
        {/if}
      </button>
    {/each}
    <span class="completion-more">
      {pane.references.items.length}
      reference{pane.references.items.length === 1 ? "" : "s"}
    </span>
  </div>
{:else if pane.codeActions}
  {@const start = windowStart(pane.codeActions.index, pane.codeActions.items.length)}
  <div
    class="completion-popup"
    role="listbox"
    aria-label="Code actions"
    style:top="{anchor.top}px"
    style:left="{anchor.left}px"
  >
    {#each pane.codeActions.items.slice(start, start + 12) as action, offset}
      {@const index = start + offset}
      <button
        type="button"
        class="completion-row"
        class:selected={index === pane.codeActions.index}
        class:action-disabled={action.disabledReason !== null}
        role="option"
        aria-selected={index === pane.codeActions.index}
        aria-disabled={action.disabledReason !== null}
        title={action.disabledReason ?? action.title}
        onmousedown={(event) => {
          event.preventDefault();
          void editor.lsp.applyCodeAction(index).then(focusEditor);
        }}
      >
        <span class="action-title" class:preferred={action.isPreferred}>
          {action.title}
        </span>
        {#if action.kind}
          <span class="completion-kind">{action.kind}</span>
        {/if}
      </button>
    {/each}
    {#if pane.codeActions.items.length > 12}
      <span class="completion-more">
        {pane.codeActions.index + 1} of {pane.codeActions.items.length}
      </span>
    {/if}
  </div>
{:else if pane.signatureHelp}
  {@const help = pane.signatureHelp.help}
  {@const segments = signatureSegments(help)}
  {@const signature = help.signatures[help.activeSignature]}
  <div
    class="hover-popup signature-popup"
    role="tooltip"
    style:top="{anchor.top}px"
    style:left="{anchor.left}px"
  >
    <pre>{segments.before}<strong>{segments.active}</strong>{segments.after}</pre>
    {#if help.signatures.length > 1}
      <span class="completion-more">
        {help.activeSignature + 1} of {help.signatures.length}
      </span>
    {/if}
    {#if signature && signatureDocumentation(signature.documentation)}
      <p class="signature-doc">
        {signatureDocumentation(signature.documentation)}
      </p>
    {/if}
  </div>
{/if}
