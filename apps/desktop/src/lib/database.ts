/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type { DbCell, DbPage } from "@palim/editor-core";

/* Pure presentation rules for the Database panel. The shapes
 * come from the editor-core backend contract (camelCase);
 * rows arrive one page at a time and cell previews are
 * truncated backend-side with the true byte length attached,
 * so the panel can say so instead of silently showing a
 * partial value. */

/** Rows per page requested by the panel. */
export const DB_PAGE_SIZE = 100;

/** Display text for one cell, with truncation made visible. */
export function cellText(cell: DbCell): string {
  switch (cell.kind) {
    case "null":
      return "NULL";
    case "integer":
    case "real":
      return String(cell.value);
    case "text":
      return cell.truncated
        ? `${cell.value}... (${formatSize(cell.bytes)} total)`
        : cell.value;
    case "blob":
      return cell.truncated
        ? `binary, ${formatSize(cell.bytes)}: ${cell.previewHex}...`
        : `binary, ${formatSize(cell.bytes)}: ${cell.previewHex}`;
  }
}

/** Human size for a truncated cell's true length. */
function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

/** Whether a cell is SQL NULL, for muted rendering. */
export function cellIsNull(cell: DbCell): boolean {
  return cell.kind === "null";
}

/** "Rows 101-200" style label for the current page. */
export function pageLabel(page: DbPage): string {
  if (page.rows.length === 0) return "No rows";
  const first = page.offset + 1;
  const last = page.offset + page.rows.length;
  const range = `Rows ${first}-${last}`;
  if (page.truncated) return `${range}, page truncated at the size limit`;
  return page.hasMore ? `${range}, more available` : range;
}

/** Mode badge for an open session, shown once in the head. */
export function modeLabel(summary: {
  kind: "sqlite" | "postgres";
  writable: boolean;
  inTransaction: boolean;
}): string {
  const engine = summary.kind === "postgres" ? "PostgreSQL" : "SQLite";
  const access = summary.writable ? "writable" : "read-only";
  /* Transaction state is not repeated here: the Commit
   * and Roll back buttons already show it. */
  return `${engine} · ${access}`;
}
