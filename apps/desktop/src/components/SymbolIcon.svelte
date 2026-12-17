<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import type { OutlineKind } from "@/lib/format";

  let { kind }: { kind: OutlineKind } = $props();

  const labels: Record<OutlineKind, string> = {
    class: "Class",
    interface: "Interface",
    function: "Function",
    method: "Method",
    constant: "Constant",
    module: "Module",
    definition: "Definition",
  };
</script>

<span
  class="symbol-icon symbol-{kind}"
  title={labels[kind]}
  aria-label={labels[kind]}
  role="img"
>
  <svg viewBox="0 0 18 18" aria-hidden="true">
    {#if kind === "class"}
      <!-- Cube: a concrete type with members. -->
      <path d="m9 2.2 5.6 3.1v6.4L9 14.8l-5.6-3.1V5.3Z" />
      <path d="m3.6 5.5 5.4 3 5.4-3M9 8.5v6" />
    {:else if kind === "interface"}
      <!-- Open diamond: a contract, deliberately unfilled. -->
      <path d="M9 2.4 14.8 9 9 15.6 3.2 9Z" />
      <path d="M9 5.7 12.1 9 9 12.3 5.9 9Z" />
    {:else if kind === "function"}
      <!-- Integral-like curve: callable behavior. -->
      <path d="M11.8 3.2c-2.7-.8-4.3.7-4.5 3.2L7 12.1c-.1 1.5-.8 2.4-2.1 2.7" />
      <path d="M4.6 7.1h5.2" />
    {:else if kind === "method"}
      <!-- Function curve anchored to an object dot. -->
      <circle class="symbol-dot" cx="4" cy="13.7" r="1.35" />
      <path d="M12.3 3.1c-2.6-.7-4.1.8-4.3 3.2l-.3 5.2c0 1-.5 1.8-1.4 2.2" />
      <path d="M5.5 7h5" />
    {:else if kind === "constant"}
      <!-- Pi over a base: a fixed named value. -->
      <path d="M4.2 5.2h9.6M6.1 5.2v7M11.9 5.2v7" />
      <path d="M4.2 14.4h9.6" />
    {:else if kind === "module"}
      <!-- Stacked sheets: a namespace container. -->
      <path d="m9 2.5 5.8 2.9L9 8.3 3.2 5.4Z" />
      <path d="m3.7 9 5.3 2.7L14.3 9M3.7 12.3 9 15l5.3-2.7" />
    {:else}
      <path d="M9 3.2 14 9l-5 5.8L4 9Z" />
      <circle class="symbol-dot" cx="9" cy="9" r="1.25" />
    {/if}
  </svg>
</span>
