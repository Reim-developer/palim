/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type {
  ImageData,
  LspCodeAction,
  LspCompletion,
  LspLocation,
  LspSignatureHelp,
  LspStatus,
  Match,
} from "@palim/editor-core";
import type { Diagnostic } from "@palim/settings";
import type { StatsView } from "@/lib/backend";
import { selectionRange } from "@/lib/format";
import type { Pos, SelectionRange } from "@/lib/format";

/* One editor group's view of its active document.
 *
 * Each group owns a PaneView: cursor, scroll, selection, find,
 * filter, image, diagnostics, and popups are per group, so the
 * same document open in two groups keeps two independent views
 * over one backend document. The store's document operations act
 * on the focused group's pane; inactive panes render from their
 * own state and are refreshed when the document changes under
 * them. The webview only ever holds the visible window of lines
 * (`lines` at `topLine`), per pane. */

export class PaneView {
  stats = $state<StatsView | null>(null);
  topLine = $state(0);
  cursor = $state<Pos>({ line: 0, column: 0 });
  anchor = $state<Pos | null>(null);
  selecting = $state(false);
  lines = $state<string[]>([]);
  /** Original line number per rendered row; identity unfiltered. */
  rowLines = $state<number[]>([]);
  /** Log filter bar: only matching lines render, gutter keeps
   * original numbers. The view is read-only while filtered. */
  filterOpen = $state(false);
  filterQuery = $state("");
  /** Matching-line count, or null when unfiltered. */
  filterTotal = $state<number | null>(null);
  /** Tail following (tail -f) for this pane's document. */
  followTail = $state(false);
  matches = $state<Match[]>([]);
  matchQuery = $state("");
  /** In-editor find bar (Ctrl+F), not a side panel. */
  findOpen = $state(false);
  findReplaceOpen = $state(false);
  findQuery = $state("");
  findReplacement = $state("");
  /** Index into matches, or -1 before the first jump. */
  currentMatch = $state(-1);
  /** Image bytes for the active image document. */
  imageData = $state<ImageData | null>(null);
  /** Why the active image cannot be shown, when it cannot. */
  imageError = $state("");
  /** Diagnostics for the active document: settings schema
   * problems, or language-server diagnostics. One list, one
   * rendering path. */
  diagnostics = $state<Diagnostic[]>([]);
  /** Language-server state for the active document. */
  lspStatus = $state<LspStatus | null>(null);
  /** Open completion popup, anchored at the cursor it was
   * requested for. */
  completion = $state<{
    items: LspCompletion[];
    index: number;
    line: number;
    column: number;
  } | null>(null);
  /** Open hover tooltip. */
  hover = $state<{ text: string; line: number; column: number } | null>(null);
  /** Open rename prompt, anchored at the symbol it renames. */
  rename = $state<{ name: string; line: number; column: number } | null>(null);
  /** Open references list. */
  references = $state<{ items: LspLocation[]; index: number } | null>(null);
  /** Open code-actions list. */
  codeActions = $state<{ items: LspCodeAction[]; index: number } | null>(null);
  /** Open signature help, anchored at the cursor. */
  signatureHelp = $state<{
    help: LspSignatureHelp;
    line: number;
    column: number;
  } | null>(null);
  viewportLines = $state(40);

  selection: SelectionRange | null = $derived(
    selectionRange(this.anchor, this.cursor),
  );

  /** Rows in the current view: filtered count or all lines. */
  viewRows: number = $derived(this.filterTotal ?? this.stats?.lines ?? 0);
  filtered: boolean = $derived(this.filterTotal !== null);
  /** The active document is a read-only image view. */
  isImage: boolean = $derived(this.stats?.kind === "image");
}

/** One editor group: its own tab order, active tab, and pane. */
export interface EditorGroup {
  id: number;
  tabIds: number[];
  activeId: number | null;
  pane: PaneView;
  /** Cursor and scroll per tab, restored on switch within the
   * group. */
  viewStates: Map<number, { cursor: Pos; topLine: number }>;
}

export function createGroup(id: number): EditorGroup {
  return {
    id,
    tabIds: [],
    activeId: null,
    pane: new PaneView(),
    viewStates: new Map(),
  };
}
