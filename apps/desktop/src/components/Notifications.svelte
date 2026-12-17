<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import Icon from "@/components/Icon.svelte";
  import { editor } from "@/state/editor.svelte";

  /* Error notifications in the VS Code manner: light cards in
   * the bottom-right corner, full message wrapped, one close
   * button, no backdrop and no focus theft. Typing continues
   * underneath; a notification leaves only when dismissed. */
</script>

{#if editor.notifications.length > 0}
  <div class="notifications" aria-live="polite">
    {#each editor.notifications as notification (notification.id)}
      <div class="notification" role="alert">
        <span class="notification-icon" aria-hidden="true">!</span>
        <p class="notification-text">{notification.message}</p>
        <button
          type="button"
          class="icon-btn small notification-close"
          title="Dismiss"
          aria-label="Dismiss notification"
          onclick={() => editor.dismissNotification(notification.id)}
        >
          <Icon name="close" />
        </button>
      </div>
    {/each}
  </div>
{/if}
