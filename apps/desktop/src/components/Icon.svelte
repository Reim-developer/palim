<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  type IconName =
    | "logo"
    | "search"
    | "focus"
    | "files"
    | "layers"
    | "outline"
    | "gear"
    | "close"
    | "undo"
    | "redo"
    | "save"
    | "file"
    | "image"
    | "folder"
    | "plus"
    | "open"
    | "refresh"
    | "new-file"
    | "new-folder"
    | "collapse"
    | "cut"
    | "copy"
    | "paste"
    | "trash"
    | "reveal"
    | "rename"
    | "split-right"
    | "split-down"
    | "terminal"
    | "database"
    | "git"
    | "merge"
    | "plugin";

  let { name, class: className = "" }: { name: IconName; class?: string } =
    $props();
</script>

{#if name === "logo"}
  <svg class={className} viewBox="0 0 24 24" aria-hidden="true">
    <path class="strata-top" d="M12 2.5 21 7l-9 4.5L3 7Z" />
    <path class="strata-mid" d="m3.6 11.4 8.4 4.2 8.4-4.2" />
    <path class="strata-low" d="m3.6 15.6 8.4 4.2 8.4-4.2" />
  </svg>
{:else}
  <svg class={className} viewBox="0 0 16 16" aria-hidden="true">
    {#if name === "search"}
      <circle cx="7" cy="7" r="4.5" /><path d="m10.5 10.5 3 3" />
    {:else if name === "focus"}
      <path d="M2.5 6V2.5H6M10 2.5h3.5V6M13.5 10v3.5H10M6 13.5H2.5V10" />
    {:else if name === "files" || name === "folder"}
      <path
        d="M1.5 4.5a1 1 0 0 1 1-1h3l1.5 2h6.5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1Z"
      />
    {:else if name === "layers"}
      <path d="m8 1.8 6.2 3.1L8 8 1.8 4.9Z" />
      <path d="m2.2 8.2 5.8 2.9 5.8-2.9M2.2 11.4 8 14.3l5.8-2.9" />
    {:else if name === "outline"}
      <path d="M5.5 3h8M5.5 8h8M5.5 13h8M2.5 3h.01M2.5 8h.01M2.5 13h.01" />
    {:else if name === "gear"}
      <circle cx="8" cy="8" r="2.2" />
      <path
        d="M8 1.8v2M8 12.2v2M1.8 8h2M12.2 8h2M3.6 3.6l1.4 1.4M11 11l1.4 1.4M12.4 3.6 11 5M5 11l-1.4 1.4"
      />
    {:else if name === "close"}
      <path d="m4 4 8 8M12 4l-8 8" />
    {:else if name === "undo"}
      <path d="M6.5 3.5 3 7l3.5 3.5M3 7h6a4 4 0 0 1 0 8H7" />
    {:else if name === "redo"}
      <path d="m9.5 3.5 3.5 3.5-3.5 3.5M13 7H7a4 4 0 0 0 0 8h2" />
    {:else if name === "save"}
      <path d="M3 2.5h8L13.5 5v8.5h-11Z M5 2.5v4h6v-4M5 13.5v-4h6v4" />
    {:else if name === "plus"}
      <path d="M8 3v10M3 8h10" />
    {:else if name === "open"}
      <path d="M1.5 13.5v-9a1 1 0 0 1 1-1h3l1.5 2h6.5a1 1 0 0 1 1 1v1.5M3.5 13.5 5 8h9.5l-1.5 5.5Z" />
    {:else if name === "refresh"}
      <path d="M13.5 8a5.5 5.5 0 1 1-1.6-3.9M13.7 1.8v3h-3" />
    {:else if name === "image"}
      <rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" />
      <circle cx="5.2" cy="6" r="1.1" />
      <path d="m2.5 12.5 3.5-3.5 2.5 2.5 2-2 3 3" />
    {:else if name === "new-file"}
      <path d="M4 1.5h5.5L12.5 4.5v10h-8.5Z M9.5 1.5v3h3M8 7v5M5.5 9.5h5" />
    {:else if name === "new-folder"}
      <path d="M1.5 4.5a1 1 0 0 1 1-1h3l1.5 2h6.5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1Z M8 7.5v4M6 9.5h4" />
    {:else if name === "collapse"}
      <path d="m3 6 5-3.5L13 6M3 11l5-3.5 5 3.5" />
    {:else if name === "cut"}
      <circle cx="4" cy="4" r="2" /><circle cx="4" cy="12" r="2" />
      <path d="m5.7 5.3 7.8 7.2M5.7 10.7l7.8-7.2" />
    {:else if name === "copy"}
      <rect x="5" y="5" width="8.5" height="9" rx="1" />
      <path d="M11 5V3.5a1 1 0 0 0-1-1H3.5a1 1 0 0 0-1 1V11a1 1 0 0 0 1 1H5" />
    {:else if name === "paste"}
      <rect x="3.5" y="3" width="9" height="11" rx="1" />
      <path d="M6 3a2 2 0 0 1 4 0M6 8h4M6 11h4" />
    {:else if name === "trash"}
      <path d="M2.5 4h11M6.5 4V2.5h3V4M4 4l.7 9.5h6.6L12 4M6.5 6.5v5M9.5 6.5v5" />
    {:else if name === "reveal"}
      <path d="M1.5 13.5v-9a1 1 0 0 1 1-1h3l1.5 2h6.5a1 1 0 0 1 1 1v1.5M3.5 13.5 5 8h9.5l-1.5 5.5Z M8 11V9M6.5 10 8 8.5 9.5 10" />
    {:else if name === "rename"}
      <path d="m10.5 2.5 3 3L6 13H3v-3Z M9 4l3 3" />
    {:else if name === "split-right"}
      <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
      <path d="M8 2.5v11M10.2 6.2 12 8l-1.8 1.8" />
    {:else if name === "split-down"}
      <rect x="2" y="2.5" width="12" height="11" rx="1.5" />
      <path d="M2 8h12M6.2 9.8 8 11.6l1.8-1.8" />
    {:else if name === "terminal"}
      <rect x="1.8" y="2.8" width="12.4" height="10.4" rx="1.5" />
      <path d="m4.5 6 2.5 2-2.5 2M8.5 10.5h3" />
    {:else if name === "git"}
      <circle cx="5" cy="3.5" r="1.8" /><circle cx="5" cy="12.5" r="1.8" />
      <circle cx="11.5" cy="5.5" r="1.8" />
      <path d="M5 5.3v5.4M11.5 7.3c0 3-3.5 2.4-5.2 3.6" />
    {:else if name === "database"}
      <ellipse cx="8" cy="3.2" rx="5.2" ry="1.9" />
      <path d="M2.8 3.2v9.6c0 1 2.3 1.9 5.2 1.9s5.2-.9 5.2-1.9V3.2" />
      <path d="M2.8 8c0 1 2.3 1.9 5.2 1.9s5.2-.9 5.2-1.9" />
    {:else if name === "merge"}
      <circle cx="4.5" cy="3.5" r="1.8" /><circle cx="4.5" cy="12.5" r="1.8" />
      <circle cx="11.5" cy="12.5" r="1.8" />
      <path d="M4.5 5.3v5.4M11.5 10.7V8.5a2 2 0 0 0-2-2H6.3" />
    {:else if name === "plugin"}
      <path d="M6 1.8v3M10 1.8v3M4.5 4.8h7v3a3.5 3.5 0 0 1-7 0Z" />
      <path d="M8 11.3v2.9" />
    {:else if name === "file"}
      <path d="M4 1.5h5.5L12.5 4.5v10h-8.5Z M9.5 1.5v3h3" />
    {/if}
  </svg>
{/if}
