/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Focus helpers for the few surfaces other components must summon:
 * the editor surface and the find fields. The
 * panels stay mounted while hidden, so these elements always exist;
 * focusing is deferred a tick so a just-unhidden panel is visible. */

export const EDITOR_ID = "palim-editor";
export const FIND_QUERY_ID = "palim-find-query";
export const FIND_REPLACEMENT_ID = "palim-find-replacement";
export const FILTER_QUERY_ID = "palim-filter-query";
export const SEARCH_QUERY_ID = "palim-search-query";

function focusById(id: string, select: boolean): void {
  window.setTimeout(() => {
    const el = document.getElementById(id);
    if (el instanceof HTMLInputElement) {
      el.focus();
      if (select) el.select();
    } else {
      el?.focus();
    }
  }, 0);
}

export function focusEditor(): void {
  focusById(EDITOR_ID, false);
}

export function focusFindQuery(): void {
  focusById(FIND_QUERY_ID, true);
}

export function focusFilterQuery(): void {
  focusById(FILTER_QUERY_ID, true);
}

export function focusSearchQuery(): void {
  focusById(SEARCH_QUERY_ID, true);
}

export function focusReplacement(): void {
  focusById(FIND_REPLACEMENT_ID, true);
}

export function isEditableTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    (target instanceof HTMLElement && target.isContentEditable)
  );
}
