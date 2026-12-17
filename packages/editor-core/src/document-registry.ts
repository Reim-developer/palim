/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The tab summaries a backend caches locally, in tab order.
 * Every result that carries document state upserts its
 * summary here, so the UI reads one list whichever backend
 * is live. */

import type { DocumentSummary, Stats } from "./types";

export class DocumentRegistry {
  readonly docs: DocumentSummary[] = [];

  /** Records the summary for `stats`, appending a new tab or
   * updating the existing one in place. Returns `stats` so
   * callers can pass results through. */
  upsert(stats: Stats): Stats {
    const summary: DocumentSummary = {
      id: stats.id,
      kind: stats.kind,
      name: stats.name,
      path: stats.path,
      dirty: stats.dirty,
    };
    const index = this.docs.findIndex((doc) => doc.id === stats.id);
    if (index === -1) this.docs.push(summary);
    else this.docs[index] = summary;
    return stats;
  }

  /** Upserts the stats a pending call resolves to. */
  async tracked(pending: Promise<Stats>): Promise<Stats> {
    return this.upsert(await pending);
  }

  /** Replaces the whole list, keeping the array identity the
   * UI already holds. */
  replace(listed: DocumentSummary[]): DocumentSummary[] {
    this.docs.splice(0, this.docs.length, ...listed);
    return this.docs;
  }
}
