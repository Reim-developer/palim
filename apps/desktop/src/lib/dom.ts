/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Focus helpers for the few surfaces other components must summon:
 * the focused editor group's surface and its find fields. Each
 * group renders its own surface and find bar; the focused group
 * is marked data-group-active, and these helpers target it.
 * Focusing is deferred a tick so a just-unhidden panel or a
 * just-created group is in the DOM. */

export const EDITOR_ID = "palim-editor";
export const FIND_QUERY_ID = "palim-find-query";
export const FIND_REPLACEMENT_ID = "palim-find-replacement";
export const FILTER_QUERY_ID = "palim-filter-query";
export const SEARCH_QUERY_ID = "palim-search-query";

function focusElement(el: Element | null, select: boolean): void {
  window.setTimeout(() => {
    if (el instanceof HTMLInputElement) {
      el.focus();
      if (select) el.select();
    } else if (el instanceof HTMLElement) {
      el.focus();
    }
  }, 0);
}

function activeGroupElement(selector: string): Element | null {
  return document.querySelector(
    `[data-group-active="true"] ${selector}`,
  );
}

export function focusEditor(): void {
  focusElement(activeGroupElement(".editor"), false);
}

export function focusFindQuery(): void {
  focusElement(activeGroupElement(".find-query-input"), true);
}

export function focusFilterQuery(): void {
  focusElement(activeGroupElement(".filter-query-input"), true);
}

export function focusSearchQuery(): void {
  const el = document.getElementById(SEARCH_QUERY_ID);
  focusElement(el, true);
}

export function focusReplacement(): void {
  focusElement(activeGroupElement(".find-replacement-input"), true);
}

export function isEditableTarget(target: EventTarget | null): boolean {
  return (
    target instanceof HTMLInputElement ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    (target instanceof HTMLElement && target.isContentEditable)
  );
}
