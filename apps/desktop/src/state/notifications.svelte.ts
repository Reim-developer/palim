/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Error notifications, VS Code style: light cards in the
 * corner that never block typing, dismissed by hand. Errors
 * do not live in the status bar, where they truncate and
 * read as permanent state. */

export interface Notification {
  id: number;
  message: string;
}

/** At most this many cards stack; older ones drop off. */
const MAX_NOTIFICATIONS = 5;

export class NotificationCenter {
  items = $state<Notification[]>([]);
  #sequence = 0;

  /** Shows a message once; a repeat of a visible message
   * does not stack another card. */
  push(message: string): void {
    if (this.items.some((entry) => entry.message === message)) return;
    this.#sequence += 1;
    this.items = [
      ...this.items.slice(-(MAX_NOTIFICATIONS - 1)),
      { id: this.#sequence, message },
    ];
  }

  dismiss(id: number): void {
    this.items = this.items.filter((entry) => entry.id !== id);
  }
}
