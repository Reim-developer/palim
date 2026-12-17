<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";

  /* Modal choices the editor store cannot make alone: closing a
   * dirty tab (Save / Don't Save / Cancel) and, in the preview
   * where no native save dialog exists, naming the file to save
   * as. Escape cancels either. */

  let saveAsName = $state("");
  let saveAsInput: HTMLInputElement | undefined = $state(undefined);
  let saveButton: HTMLButtonElement | undefined = $state(undefined);

  $effect(() => {
    if (editor.saveAsPrompt) {
      saveAsName = editor.saveAsPrompt.name;
      saveAsInput?.focus();
      saveAsInput?.select();
    }
  });

  $effect(() => {
    if (editor.pendingClose) saveButton?.focus();
  });

  function confirmClose(action: "save" | "discard" | "cancel"): void {
    void editor.confirmClose(action).then(focusEditor);
  }

  function confirmSaveAs(): void {
    void editor.confirmSaveAs(saveAsName).then(focusEditor);
  }

  function cancelSaveAs(): void {
    editor.cancelSaveAs();
    focusEditor();
  }

  function confirmEncodingReopen(): void {
    void editor.confirmEncodingReopen().then(focusEditor);
  }

  function cancelEncodingReopen(): void {
    editor.cancelEncodingReopen();
    focusEditor();
  }
</script>

{#if editor.pendingClose}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="palette dialog-backdrop"
    onmousedown={(event) => {
      if (event.target === event.currentTarget) confirmClose("cancel");
    }}
  >
    <div class="dialog-card" role="alertdialog" aria-label="Close document">
      <p class="dialog-text">
        Save changes to <strong>{editor.pendingClose.name}</strong>?
      </p>
      <div class="dialog-actions">
        <button
          type="button"
          class="text-btn dialog-primary"
          bind:this={saveButton}
          onclick={() => confirmClose("save")}
        >
          Save
        </button>
        <button
          type="button"
          class="text-btn dialog-quiet"
          onclick={() => confirmClose("discard")}
        >
          Don't Save
        </button>
        <button
          type="button"
          class="text-btn dialog-quiet"
          onclick={() => confirmClose("cancel")}
        >
          Cancel
        </button>
      </div>
    </div>
  </div>
{/if}

{#if editor.saveAsPrompt}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="palette dialog-backdrop"
    onmousedown={(event) => {
      if (event.target === event.currentTarget) cancelSaveAs();
    }}
  >
    <div class="dialog-card" role="dialog" aria-label="Save as">
      <p class="dialog-text">Save as</p>
      <p class="dialog-note">
        The web preview downloads the file under this name; it cannot
        write to a folder.
      </p>
      <input
        class="field-input dialog-input"
        type="text"
        spellcheck="false"
        aria-label="File name"
        bind:this={saveAsInput}
        bind:value={saveAsName}
        onkeydown={(event) => {
          if (event.key === "Enter") confirmSaveAs();
          if (event.key === "Escape") cancelSaveAs();
        }}
      />
      <div class="dialog-actions">
        <button
          type="button"
          class="text-btn dialog-primary"
          onclick={confirmSaveAs}
        >
          Save
        </button>
        <button
          type="button"
          class="text-btn dialog-quiet"
          onclick={cancelSaveAs}
        >
          Cancel
        </button>
      </div>
    </div>
  </div>
{/if}

{#if editor.pendingEncodingReopen}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="palette dialog-backdrop"
    onmousedown={(event) => {
      if (event.target === event.currentTarget) cancelEncodingReopen();
    }}
  >
    <div class="dialog-card" role="alertdialog" aria-label="Reopen with encoding">
      <p class="dialog-text">
        Reopen as <strong>{editor.pendingEncodingReopen}</strong>?
      </p>
      <p class="dialog-note">
        Unsaved edits are discarded; the file is decoded again
        from its saved bytes.
      </p>
      <div class="dialog-actions">
        <button
          type="button"
          class="text-btn dialog-primary"
          onclick={confirmEncodingReopen}
        >
          Reopen
        </button>
        <button
          type="button"
          class="text-btn dialog-quiet"
          onclick={cancelEncodingReopen}
        >
          Cancel
        </button>
      </div>
    </div>
  </div>
{/if}

{#if editor.pendingDelete}
  <!-- svelte-ignore a11y_no_static_element_interactions -->
  <div
    class="palette dialog-backdrop"
    onmousedown={(event) => {
      if (event.target === event.currentTarget) editor.cancelDelete();
    }}
  >
    <div class="dialog-card" role="alertdialog" aria-label="Delete">
      <p class="dialog-text">
        Delete {editor.pendingDelete.paths.length === 1
          ? "this item"
          : `${editor.pendingDelete.paths.length} items`}?
      </p>
      <p class="dialog-note">
        Unsaved edits in {editor.pendingDelete.dirtyNames.join(", ")}
        will be lost. On the desktop the item moves to the system
        trash.
      </p>
      <div class="dialog-actions">
        <button
          type="button"
          class="text-btn dialog-primary"
          onclick={() => void editor.confirmDelete().then(focusEditor)}
        >
          Delete
        </button>
        <button
          type="button"
          class="text-btn dialog-quiet"
          onclick={() => editor.cancelDelete()}
        >
          Cancel
        </button>
      </div>
    </div>
  </div>
{/if}
