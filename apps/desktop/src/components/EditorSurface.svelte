<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { isSettingsPath } from "@palim/settings";
  import ContextMenu from "@/components/ContextMenu.svelte";
  import LspPopups from "@/components/LspPopups.svelte";
  import type { ContextMenuItem } from "@/components/ContextMenu.svelte";
  import Icon from "@/components/Icon.svelte";
  import ImageViewer from "@/components/ImageViewer.svelte";
  import { focusEditor, focusFilterQuery, focusFindQuery } from "@/lib/dom";
  import { PALIM_PATHS_TYPE } from "@/lib/drop";
  import { charLength, clamp } from "@/lib/format";
  import type { Pos } from "@/lib/format";
  import { highlightLines } from "@/lib/highlight";
  import { buildLineSegments } from "@/lib/segments";
  import type { SyntaxSpan } from "@/lib/segments";
  import { treeSitterLanguage } from "@/lib/treesitter";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";

  /* One editor group's sheet: tabs, breadcrumbs, and a
   * virtualized window of lines from the group's own pane.
   * Only the visible window is in the DOM; Svelte's compiled
   * each-block reuses row nodes by index as the window slides,
   * so scrolling touches text nodes, not structure. Actions act
   * on the focused group, so interacting with a group focuses
   * it first (mousedown capture); wheel scrolling is the
   * exception and scrolls the group under the pointer. */

  let { groupId }: { groupId: number } = $props();

  /* Spread into a fresh object on every groups change: the
   * group object itself is mutated in place (tab order, active
   * tab), and a derived returning the same identity would
   * never invalidate the tab row below. The pane reference is
   * shared, so view state is unaffected. */
  const group = $derived({
    ...(editor.groups.find((entry) => entry.id === groupId) ??
      editor.activeGroup),
  });
  const pane = $derived(group.pane);
  const isActive = $derived(editor.activeGroupId === groupId);
  const tabs = $derived(
    group.tabIds
      .map((id) => editor.docs.find((doc) => doc.id === id))
      .filter((doc) => doc !== undefined),
  );

  function focusGroup(): void {
    if (!isActive) void editor.focusGroup(groupId);
  }

  const LINE_HEIGHT = 20;

  let editorEl: HTMLDivElement | undefined = $state(undefined);
  let scrollbarEl: HTMLDivElement | undefined = $state(undefined);
  let editorHeight = $state(0);
  let editorWidth = $state(0);
  /* Horizontal offset for long lines; the caret stays visible. */
  let scrollX = $state(0);
  let scrolledDocId = -1;
  let dragging = false;
  let scrollbarDragging = false;
  let charWidth = 7.8;

  /* Tree-sitter spans for the visible window. Null while no
   * grammar applies; an empty array per line while loading,
   * so Python/JS/TS never flash regex tinting. */
  let syntaxSpans = $state<SyntaxSpan[][] | null>(null);
  let highlightToken = 0;
  $effect(() => {
    const path = pane.stats?.path ?? pane.stats?.name;
    const lines = [...pane.lines];
    const token = ++highlightToken;
    if (!treeSitterLanguage(path)) {
      syntaxSpans = null;
      return;
    }
    syntaxSpans = lines.map(() => []);
    void highlightLines(lines, path)
      .then((spans) => {
        if (token === highlightToken) syntaxSpans = spans;
      })
      .catch(() => {
        if (token === highlightToken) syntaxSpans = lines.map(() => []);
      });
  });


  /* Tab drag reorder and tab context menu. */
  let tabMenu = $state<{ x: number; y: number; items: ContextMenuItem[] } | null>(
    null,
  );
  let tabDrop = $state<{ id: number; after: boolean } | null>(null);

  function onTabContextMenu(
    event: MouseEvent,
    doc: { id: number; path: string | null },
  ): void {
    event.preventDefault();
    const items: ContextMenuItem[] = [
      {
        label: "Close",
        icon: "close",
        hint: keyBindings.hintFor("closeTab"),
        action: () => void editor.closeDocument(doc.id, groupId),
      },
      {
        label: "Close Others",
        icon: "close",
        disabled: tabs.length < 2,
        action: () => void editor.closeOthers(doc.id, groupId),
      },
      {
        label: "Close Saved",
        icon: "close",
        action: () => void editor.closeSaved(groupId),
      },
      { label: "", separator: true },
      {
        label: "Split Right",
        icon: "split-right",
        hint: keyBindings.hintFor("splitRight"),
        action: () =>
          void editor.splitEditor("row", doc.id, groupId).then(focusEditor),
      },
      {
        label: "Split Down",
        icon: "split-down",
        hint: keyBindings.hintFor("splitDown"),
        action: () =>
          void editor.splitEditor("column", doc.id, groupId).then(focusEditor),
      },
      {
        label: "Close Group",
        icon: "close",
        hint: keyBindings.hintFor("closeGroup"),
        disabled: editor.groups.length < 2,
        action: () => void editor.closeGroup(groupId).then(focusEditor),
      },
    ];
    if (doc.path) {
      items.push(
        { label: "", separator: true },
        {
          label: "Copy Path",
          icon: "copy",
          action: () => void editor.copyPath(doc.path ?? "", false),
        },
        {
          label: "Copy Relative Path",
          icon: "copy",
          action: () => void editor.copyPath(doc.path ?? "", true),
        },
        ...(editor.backendKind === "tauri"
          ? [
              {
                label: "Reveal in File Manager",
                icon: "reveal" as const,
                action: () => void editor.revealEntry(doc.path ?? ""),
              },
            ]
          : []),
      );
    }
    tabMenu = { x: event.clientX, y: event.clientY, items };
  }

  function onTabDragStart(event: DragEvent, id: number): void {
    event.dataTransfer?.setData(
      "application/x-palim-tab",
      JSON.stringify({ id, groupId }),
    );
    if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
  }

  function draggedTab(
    event: DragEvent,
  ): { id: number; groupId: number } | null {
    try {
      const parsed = JSON.parse(
        event.dataTransfer?.getData("application/x-palim-tab") ?? "",
      ) as { id?: unknown; groupId?: unknown };
      return typeof parsed.id === "number" &&
        typeof parsed.groupId === "number"
        ? { id: parsed.id, groupId: parsed.groupId }
        : null;
    } catch {
      return null;
    }
  }

  function onTabDragOver(event: DragEvent, id: number): void {
    if (!event.dataTransfer?.types.includes("application/x-palim-tab")) return;
    event.preventDefault();
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    tabDrop = { id, after: event.clientX > rect.left + rect.width / 2 };
  }

  function onTabDrop(event: DragEvent, id: number): void {
    event.preventDefault();
    event.stopPropagation();
    const dragged = draggedTab(event);
    const after = tabDrop?.after ?? false;
    tabDrop = null;
    dropEdge = null;
    if (!dragged || (dragged.id === id && dragged.groupId === groupId)) {
      return;
    }
    const ids = group.tabIds.filter((known) => known !== dragged.id);
    const at = ids.indexOf(id) + (after ? 1 : 0);
    void editor
      .moveTab(dragged.id, dragged.groupId, groupId, at)
      .then(focusEditor);
  }

  /* Dropping a tab or explorer files on the sheet: the center
   * moves/opens in this group, an edge splits the group first,
   * as in VS Code. */
  type DropEdge = "left" | "right" | "top" | "bottom" | "center";
  let dropEdge = $state<DropEdge | null>(null);

  function dropEdgeAt(event: DragEvent): DropEdge {
    const rect = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const x = (event.clientX - rect.left) / rect.width;
    const y = (event.clientY - rect.top) / rect.height;
    if (x < 0.2) return "left";
    if (x > 0.8) return "right";
    if (y < 0.2) return "top";
    if (y > 0.8) return "bottom";
    return "center";
  }

  function onSheetDragOver(event: DragEvent): void {
    const types = event.dataTransfer?.types ?? [];
    if (
      !types.includes("application/x-palim-tab") &&
      !types.includes(PALIM_PATHS_TYPE)
    ) {
      return;
    }
    event.preventDefault();
    event.stopPropagation();
    if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    dropEdge = dropEdgeAt(event);
  }

  function onSheetDrop(event: DragEvent): void {
    const edge = dropEdgeAt(event);
    dropEdge = null;
    const dragged = draggedTab(event);
    if (dragged) {
      event.preventDefault();
      event.stopPropagation();
      if (edge === "center") {
        void editor
          .moveTab(dragged.id, dragged.groupId, groupId)
          .then(focusEditor);
      } else {
        void editor
          .dropTabOnEdge(dragged.id, dragged.groupId, groupId, edge)
          .then(focusEditor);
      }
      return;
    }
    const internal = event.dataTransfer?.getData(PALIM_PATHS_TYPE);
    if (internal) {
      event.preventDefault();
      event.stopPropagation();
      try {
        const paths = JSON.parse(internal) as string[];
        const [first, ...rest] = paths;
        if (first) {
          void editor
            .openPathInGroup(
              first,
              groupId,
              edge === "center" ? undefined : edge,
            )
            .then(async () => {
              for (const path of rest) {
                await editor.openPath(path);
              }
              focusEditor();
            });
        }
      } catch {
        /* Malformed payload: nothing to open. */
      }
    }
  }

  const breadcrumbs = $derived.by((): string[] => {
    const path = pane.stats?.path;
    if (!path) return [];
    const parts = path.split(/[\\/]/).filter(Boolean).slice(0, -1);
    return path.startsWith("/") ? ["/", ...parts] : parts;
  });

  /* Scrollbar marks sample evenly past the cap, so the map
   * covers the whole document instead of only its head. */
  function sampled<T>(items: T[], cap: number): T[] {
    if (items.length <= cap) return items;
    const stride = items.length / cap;
    return Array.from({ length: cap }, (_, i) => items[Math.floor(i * stride)] as T);
  }

  const thumb = $derived.by(() => {
    if (!pane.stats || editorHeight === 0) return null;
    const total = Math.max(1, pane.viewRows);
    const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
    const height = Math.max(28, (visible / total) * editorHeight);
    const maxTop = Math.max(1, total - visible);
    const top = clamp(
      (pane.topLine / maxTop) * (editorHeight - height),
      0,
      Math.max(0, editorHeight - height),
    );
    return { height, top };
  });

  function measureCharWidth(): number {
    const canvas = document.createElement("canvas").getContext("2d");
    if (!canvas) return charWidth;
    canvas.font = "13px 'JetBrains Mono', ui-monospace, monospace";
    charWidth = canvas.measureText("M").width || charWidth;
    return charWidth;
  }

  function positionFromEvent(event: MouseEvent): Pos | null {
    if (!editorEl || !pane.stats) return null;
    const rect = editorEl.getBoundingClientRect();
    const row =
      pane.topLine + Math.floor((event.clientY - rect.top - 6) / LINE_HEIGHT);
    const clampedRow = clamp(row, 0, Math.max(0, pane.viewRows - 1));
    const clampedLine =
      pane.rowLines[clampedRow - pane.topLine] ?? clampedRow;
    const text = pane.lines[clampedRow - pane.topLine] ?? "";
    const column = Math.round(
      (event.clientX - rect.left - 70 + scrollX) / measureCharWidth(),
    );
    return {
      line: clampedLine,
      column: clamp(column, 0, charLength(text)),
    };
  }

  function onMouseDown(event: MouseEvent): void {
    if (event.button !== 0) return;
    const pos = positionFromEvent(event);
    if (!pos) return;
    if (event.ctrlKey || event.metaKey) {
      void editor.goToDefinition(pos).then(focusEditor);
      return;
    }
    dragging = true;
    void editor.mouseDown(pos, event.shiftKey);
    focusEditor();
  }

  /* Hover dwell: resting the mouse on a word asks the language
   * server; moving or dragging dismisses it. */
  let hoverTimer: ReturnType<typeof setTimeout> | null = null;
  let hoverPos: Pos | null = null;

  function onMouseMove(event: MouseEvent): void {
    if (dragging) {
      const pos = positionFromEvent(event);
      if (pos) void editor.mouseDrag(pos);
      return;
    }
    if (!isActive || pane.completion) return;
    const pos = positionFromEvent(event);
    if (!pos) return;
    if (
      hoverPos &&
      hoverPos.line === pos.line &&
      hoverPos.column === pos.column
    ) {
      return;
    }
    hoverPos = pos;
    editor.closeHover();
    if (hoverTimer) clearTimeout(hoverTimer);
    hoverTimer = setTimeout(() => {
      hoverTimer = null;
      void editor.showHover(pos);
    }, 550);
  }

  /* Right-click menu in the text: clipboard, select all, and
   * search for the selection without leaving the editor. */
  let contextMenu = $state<{ x: number; y: number } | null>(null);
  let findTimer: ReturnType<typeof setTimeout> | null = null;

  function onContextMenu(event: MouseEvent): void {
    if (!pane.stats) return;
    event.preventDefault();
    const pos = positionFromEvent(event);
    const sel = pane.selection;
    const inside =
      pos && sel &&
      (pos.line > sel.start.line ||
        (pos.line === sel.start.line && pos.column >= sel.start.column)) &&
      (pos.line < sel.end.line ||
        (pos.line === sel.end.line && pos.column <= sel.end.column));
    if (pos && !inside) void editor.mouseDown(pos, false);
    contextMenu = {
      x: clamp(event.clientX, 8, window.innerWidth - 248),
      y: clamp(event.clientY, 8, window.innerHeight - 300),
    };
  }

  function closeContextMenu(refocus = true): void {
    contextMenu = null;
    if (refocus) focusEditor();
  }

  function runContext(action: () => void | Promise<void>): void {
    contextMenu = null;
    void Promise.resolve(action()).then(focusEditor);
  }

  function searchSelection(): void {
    contextMenu = null;
    void editor.openFind().then(focusFindQuery);
  }

  /* Popup anchor for a document position, in editor-card
   * coordinates: below the line, at its column. */
  function popupAnchor(pos: Pos): { top: number; left: number } {
    const row = pane.rowLines.indexOf(pos.line);
    const gutter = Math.max(
      58,
      String(pane.stats?.lines ?? 1).length * 8 + 22,
    );
    const diagnosticsOffset =
      pane.diagnostics.length > 0
        ? 22 + Math.min(4, pane.diagnostics.length) * 20
        : 0;
    return {
      top:
        79 +
        diagnosticsOffset +
        (row === -1 ? 0 : (row + 1) * LINE_HEIGHT),
      left: clamp(
        gutter + pos.column * measureCharWidth() - scrollX,
        8,
        Math.max(8, editorWidth - 340),
      ),
    };
  }

  function onFindInput(): void {
    if (findTimer) clearTimeout(findTimer);
    findTimer = setTimeout(() => {
      findTimer = null;
      void editor.runFind(pane.findQuery, true);
    }, 150);
  }

  function onFindKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      event.preventDefault();
      void editor.findStep(event.shiftKey ? -1 : 1);
    } else if (event.key === "Escape") {
      event.preventDefault();
      editor.closeFind();
      focusEditor();
    }
  }

  let filterTimer: ReturnType<typeof setTimeout> | null = null;

  function onFilterInput(): void {
    if (filterTimer) clearTimeout(filterTimer);
    filterTimer = setTimeout(() => {
      filterTimer = null;
      void editor.applyFilter(pane.filterQuery);
    }, 300);
  }

  function onFilterKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      event.preventDefault();
      if (filterTimer) clearTimeout(filterTimer);
      void editor.applyFilter(pane.filterQuery).then(focusEditor);
    } else if (event.key === "Escape") {
      event.preventDefault();
      void editor.closeFilter().then(focusEditor);
    }
  }

  function scrollbarJump(event: MouseEvent): void {
    if (!pane.stats) return;
    const track = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const ratio = clamp((event.clientY - track.top) / track.height, 0, 1);
    const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
    void editor.scrollTo(
      Math.floor(ratio * Math.max(0, pane.viewRows - visible)),
      groupId,
    );
  }

  /* Keep the caret on screen horizontally; reset per document. */
  $effect(() => {
    const id = pane.stats?.id ?? -1;
    if (id !== scrolledDocId) {
      scrolledDocId = id;
      scrollX = 0;
      return;
    }
    if (editorWidth === 0) return;
    const caretX = pane.cursor.column * measureCharWidth();
    const view = Math.max(40, editorWidth - 94);
    if (caretX < scrollX) scrollX = caretX;
    else if (caretX > scrollX + view) scrollX = caretX - view;
  });

  $effect(() => {
    if (!editorEl) return;
    const el = editorEl;
    const observer = new ResizeObserver(() => {
      editorHeight = el.clientHeight;
      editorWidth = el.clientWidth;
      editor.setViewportLines(Math.floor(el.clientHeight / LINE_HEIGHT), groupId);
    });
    observer.observe(el);
    const onWheel = (event: WheelEvent): void => {
      if (!pane.stats) return;
      event.preventDefault();
      if (event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
        const delta = event.shiftKey ? event.deltaY : event.deltaX;
        const longest = Math.max(
          0,
          ...pane.lines.map((line) => charLength(line)),
        );
        const maxX = Math.max(
          0,
          longest * measureCharWidth() - Math.max(0, editorWidth - 94),
        );
        scrollX = clamp(scrollX + delta, 0, maxX);
        return;
      }
      void editor.scrollBy(Math.sign(event.deltaY) * 3, groupId);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    const onMouseUp = (): void => {
      dragging = false;
      scrollbarDragging = false;
      editor.mouseUp();
    };
    const onWindowMouseMove = (event: MouseEvent): void => {
      if (scrollbarDragging) {
        const track = scrollbarEl?.getBoundingClientRect();
        if (track && pane.stats) {
          const ratio = clamp((event.clientY - track.top) / track.height, 0, 1);
          const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
          void editor.scrollTo(
            Math.floor(ratio * Math.max(0, pane.viewRows - visible)),
            groupId,
          );
        }
      }
    };
    const onWindowMouseDown = (event: MouseEvent): void => {
      if (
        contextMenu &&
        !(event.target instanceof HTMLElement &&
          event.target.closest(".context-menu"))
      ) {
        contextMenu = null;
      }
    };
    const onWindowKey = (event: KeyboardEvent): void => {
      if (contextMenu && event.key === "Escape") closeContextMenu();
    };
    window.addEventListener("mousedown", onWindowMouseDown);
    window.addEventListener("keydown", onWindowKey);
    window.addEventListener("mouseup", onMouseUp);
    window.addEventListener("mousemove", onWindowMouseMove);
    return () => {
      observer.disconnect();
      el.removeEventListener("wheel", onWheel);
      window.removeEventListener("mousedown", onWindowMouseDown);
      window.removeEventListener("keydown", onWindowKey);
      window.removeEventListener("mouseup", onMouseUp);
      window.removeEventListener("mousemove", onWindowMouseMove);
    };
  });
</script>

<!-- svelte-ignore a11y_no_static_element_interactions -->
<section
  class="editor-column"
  class:active-group={isActive}
  class:inactive-group={!isActive}
  data-group-id={groupId}
  data-group-active={isActive}
  onmousedowncapture={focusGroup}
  ondragover={onSheetDragOver}
  ondragleave={(event) => {
    if (event.target === event.currentTarget) dropEdge = null;
  }}
  ondrop={onSheetDrop}
>
  <div class="card editor-card">
    <div class="tab-row">
      <div class="tabs" role="tablist">
        {#each tabs as doc (doc.id)}
          {@const active = group.activeId === doc.id}
          <div
            class="tab"
            class:active
            class:drop-before={tabDrop?.id === doc.id && !tabDrop.after}
            class:drop-after={tabDrop?.id === doc.id && tabDrop.after}
            draggable="true"
            role="tab"
            aria-selected={active}
            title={doc.path ?? doc.name}
            tabindex="-1"
            onclick={() => void editor.activateTab(doc.id, groupId).then(focusEditor)}
            onkeydown={() => {}}
            oncontextmenu={(event) => onTabContextMenu(event, doc)}
            ondragstart={(event) => onTabDragStart(event, doc.id)}
            ondragover={(event) => onTabDragOver(event, doc.id)}
            ondragleave={() => (tabDrop = null)}
            ondrop={(event) => onTabDrop(event, doc.id)}
          >
            <Icon name={doc.kind === "image" ? "image" : "file"} class="tab-icon" />
            <span>{doc.name}</span>
            {#if doc.dirty}
              <span class="dirty-dot" title="Unsaved"></span>
            {/if}
            <button
              class="tab-close"
              title="Close ({keyBindings.hintFor('closeTab')})"
              aria-label="Close {doc.name}"
              onclick={(event) => {
                event.stopPropagation();
                void editor.closeDocument(doc.id, groupId);
              }}
            >
              <Icon name="close" />
            </button>
          </div>
        {/each}
      </div>
      <div class="tab-actions">
        <button
          class="icon-btn small"
          title="New file ({keyBindings.hintFor('newFile')})"
          aria-label="New file"
          onclick={() => void editor.newDocument().then(focusEditor)}
        >
          <Icon name="plus" />
        </button>
        <button
          class="icon-btn small"
          title="Open file ({keyBindings.hintFor('openFile')})"
          aria-label="Open file"
          onclick={() => void editor.openFile().then(focusEditor)}
        >
          <Icon name="open" />
        </button>
        <button
          class="icon-btn small"
          title="Undo ({keyBindings.hintFor('undo')})"
          aria-label="Undo"
          disabled={!pane.stats || pane.stats.undoDepth === 0}
          onclick={() => void editor.undo()}
        >
          <Icon name="undo" />
        </button>
        <button
          class="icon-btn small"
          title="Redo ({keyBindings.hintFor('redo')})"
          aria-label="Redo"
          disabled={!pane.stats || pane.stats.redoDepth === 0}
          onclick={() => void editor.redo()}
        >
          <Icon name="redo" />
        </button>
        <button
          class="icon-btn small"
          title="Split editor right ({keyBindings.hintFor('splitRight')})"
          aria-label="Split editor right"
          onclick={() =>
            void editor.splitEditor("row", undefined, groupId).then(focusEditor)}
        >
          <Icon name="split-right" />
        </button>
        <button
          class="icon-btn small"
          title="Split editor down ({keyBindings.hintFor('splitDown')})"
          aria-label="Split editor down"
          onclick={() =>
            void editor
              .splitEditor("column", undefined, groupId)
              .then(focusEditor)}
        >
          <Icon name="split-down" />
        </button>
        <button
          class="icon-btn small"
          title="Save ({keyBindings.hintFor('save')})"
          aria-label="Save"
          disabled={!pane.stats || pane.isImage}
          onclick={() => void editor.save()}
        >
          <Icon name="save" />
        </button>
      </div>
    </div>

    {#if !pane.isImage}
      <div class="breadcrumbs" title={pane.stats?.path ?? undefined}>
        {#each breadcrumbs as part, index (index)}
          {#if index > 0}<span class="sep">›</span>{/if}
          <span class="crumb">{part}</span>
        {/each}
      </div>
    {/if}

    {#if pane.diagnostics.length > 0}
      <div class="diagnostics-bar" role="list" aria-label="Problems">
        {#each pane.diagnostics.slice(0, 4) as diagnostic (diagnostic.start + diagnostic.message)}
          <button
            type="button"
            class="diagnostic-row"
            class:warning={diagnostic.severity === "warning"}
            class:info={diagnostic.severity === "info"}
            onclick={() =>
              void editor
                .goTo(diagnostic.line, diagnostic.column)
                .then(focusEditor)}
          >
            <span class="where">
              {diagnostic.line + 1}:{diagnostic.column + 1}
            </span>
            <span class="message" title={diagnostic.message}>{diagnostic.message}</span>
          </button>
        {/each}
        {#if pane.diagnostics.length > 4}
          <span class="diagnostics-more">
            +{pane.diagnostics.length - 4} more
          </span>
        {/if}
      </div>
    {/if}

    {#if pane.isImage}
      <ImageViewer {pane} />
    {:else}
    <div class="editor-row">
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        id="palim-editor-{groupId}"
        class="editor"
        bind:this={editorEl}
        tabindex="0"
        role="textbox"
        aria-label="Editor surface"
        aria-multiline="true"
        onmousedown={onMouseDown}
        onmousemove={onMouseMove}
        oncontextmenu={onContextMenu}
      >
        <div class="lines">
          {#each pane.lines as text, index}
            {@const lineNo = pane.rowLines[index] ?? pane.topLine + index}
            <div
              class="line"
              class:current={isActive && lineNo === pane.cursor.line}
            >
              <span
                class="gutter"
                style:min-width="{Math.max(
                  58,
                  String(pane.stats?.lines ?? 1).length * 8 + 22,
                )}px"
              >
                {#if pane.diagnostics.some(
                  (d) => lineNo >= d.line && lineNo <= d.endLine,
                )}
                  <span
                    class="diagnostic-mark"
                    class:warning={pane.diagnostics.some(
                      (d) =>
                        d.severity === "warning" &&
                        lineNo >= d.line &&
                        lineNo <= d.endLine,
                    ) &&
                      !pane.diagnostics.some(
                        (d) =>
                          d.severity === "error" &&
                          lineNo >= d.line &&
                          lineNo <= d.endLine,
                      )}
                  ></span>
                {/if}
                {lineNo + 1}
              </span>
              <span class="text" style:transform="translateX({-scrollX}px)">
                {#each buildLineSegments({
                  text,
                  lineNo,
                  cursor: isActive ? pane.cursor : { line: -1, column: 0 },
                  selection: pane.selection,
                  matches: pane.matches,
                  matchQuery: pane.matchQuery,
                  diagnostics: pane.diagnostics,
                  language:
                    pane.stats?.path && isSettingsPath(pane.stats.path)
                      ? "jsonc"
                      : "generic",
                  syntax: syntaxSpans?.[index],
                }) as segment}
                  {#if segment.kind === "caret"}
                    <span class="caret"></span>
                  {:else}
                    <span class={segment.className} title={segment.title}
                      >{segment.text}</span
                    >
                  {/if}
                {/each}
              </span>
            </div>
          {/each}
        </div>
        {#if !pane.stats}
          <div class="welcome">
            <div class="welcome-sheets" aria-hidden="true">
              <div class="sheet sheet-back"></div>
              <div class="sheet sheet-mid"></div>
              <div class="sheet sheet-front"><Icon name="logo" /></div>
            </div>
            <div class="welcome-keys">
              <span><kbd>{keyBindings.hintFor("openFile")}</kbd> open file</span>
              <span><kbd>{keyBindings.hintFor("newFile")}</kbd> new file</span>
              <span><kbd>{keyBindings.hintFor("palette")}</kbd> commands</span>
              <span><kbd>{keyBindings.hintFor("openDirectory")}</kbd> open directory</span>
              <span><kbd>{keyBindings.hintFor("settings")}</kbd> settings</span>
              <span><kbd>{keyBindings.hintFor("splitRight")}</kbd> split editor</span>
            </div>
          </div>
        {/if}
      </div>

      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        bind:this={scrollbarEl}
        class="scrollbar"
        title="Scroll"
        onmousedown={(event) => {
          scrollbarDragging = true;
          scrollbarJump(event);
        }}
      >
        {#if pane.stats}
          <div class="scroll-marks">
            {#each sampled(pane.matches, 400) as match}
              <div
                class="scroll-mark"
                style:top="{(match.line / pane.stats.lines) * editorHeight}px"
              ></div>
            {/each}
            {#each sampled(pane.diagnostics, 400) as diagnostic}
              <div
                class="scroll-mark diagnostic"
                class:warning={diagnostic.severity === "warning"}
                style:top="{(diagnostic.line / pane.stats.lines) *
                  editorHeight}px"
              ></div>
            {/each}
            <div
              class="scroll-mark cursor"
              style:top="{(pane.cursor.line / pane.stats.lines) *
                editorHeight}px"
            ></div>
          </div>
          {#if thumb}
            <div
              class="scroll-thumb"
              style:height="{thumb.height}px"
              style:top="{thumb.top}px"
            ></div>
          {/if}
        {/if}
      </div>
    </div>
    {/if}
    {#if isActive && pane.completion && pane.stats && !pane.isImage}
      {@const anchor = popupAnchor(pane.completion)}
      <div
        class="completion-popup"
        role="listbox"
        aria-label="Completions"
        style:top="{anchor.top}px"
        style:left="{anchor.left}px"
      >
        {#each pane.completion.items.slice(0, 12) as item, index}
          <button
            type="button"
            class="completion-row"
            class:selected={index === pane.completion.index}
            role="option"
            aria-selected={index === pane.completion.index}
            onmousedown={(event) => {
              event.preventDefault();
              if (pane.completion) pane.completion.index = index;
              void editor.acceptCompletion().then(focusEditor);
            }}
          >
            <span class="completion-label">{item.label}</span>
            {#if item.kind}<span class="completion-kind">{item.kind}</span>{/if}
            {#if item.detail}
              <span class="completion-detail" title={item.detail}>{item.detail}</span>
            {/if}
          </button>
        {/each}
        {#if pane.completion.items.length > 12}
          <span class="completion-more">
            +{pane.completion.items.length - 12} more, keep typing to narrow
          </span>
        {/if}
      </div>
    {/if}

    {#if isActive && pane.stats && !pane.completion &&
      (pane.rename || pane.references || pane.codeActions || pane.signatureHelp)}
      <LspPopups {pane} anchor={popupAnchor(pane.cursor)} />
    {/if}

    {#if isActive && pane.hover && pane.stats && !pane.completion}
      {@const anchor = popupAnchor(pane.hover)}
      <div
        class="hover-popup"
        role="tooltip"
        style:top="{anchor.top}px"
        style:left="{anchor.left}px"
      >
        <pre>{pane.hover.text}</pre>
      </div>
    {/if}

  </div>
    {#if pane.filterOpen && pane.stats}
      <div class="find-bar" role="search" aria-label="Filter lines">
        <div class="find-row">
          <span class="find-spacer"></span>
          <input
            id="palim-filter-query-{groupId}"
            class="field-input find-input filter-query-input"
            type="text"
            placeholder="Filter lines containing…"
            spellcheck="false"
            aria-label="Filter lines"
            bind:value={pane.filterQuery}
            oninput={onFilterInput}
            onkeydown={onFilterKey}
          />
          <span class="find-count" aria-live="polite">
            {pane.filterTotal !== null
              ? `${pane.filterTotal.toLocaleString()} of ${pane.stats.lines.toLocaleString()}`
              : ""}
          </span>
          <button
            class="icon-btn small"
            title="Close filter (Esc)"
            aria-label="Close filter"
            onclick={() => void editor.closeFilter().then(focusEditor)}
          >
            <Icon name="close" />
          </button>
        </div>
      </div>
    {/if}

    {#if pane.findOpen && pane.stats}
      <div class="find-bar" role="search" aria-label="Find in file">
        <div class="find-row">
          <button
            class="icon-btn small"
            title={pane.findReplaceOpen ? "Hide replace" : "Show replace"}
            aria-label="Toggle replace"
            onclick={() => (pane.findReplaceOpen = !pane.findReplaceOpen)}
          >{pane.findReplaceOpen ? "▾" : "▸"}</button>
          <input
            id="palim-find-query-{groupId}"
            class="field-input find-input find-query-input"
            type="text"
            placeholder="Find"
            spellcheck="false"
            aria-label="Find"
            bind:value={pane.findQuery}
            oninput={onFindInput}
            onkeydown={onFindKey}
          />
          <span class="find-count" aria-live="polite">
            {pane.findQuery
              ? pane.matches.length === 0
                ? "No results"
                : `${pane.currentMatch + 1} of ${pane.matches.length}`
              : ""}
          </span>
          <button class="icon-btn small" title="Previous match (Shift+Enter)" aria-label="Previous match" disabled={pane.matches.length === 0} onclick={() => void editor.findStep(-1)}>↑</button>
          <button class="icon-btn small" title="Next match (Enter)" aria-label="Next match" disabled={pane.matches.length === 0} onclick={() => void editor.findStep(1)}>↓</button>
          <button class="icon-btn small" title="Close (Esc)" aria-label="Close find" onclick={() => { editor.closeFind(); focusEditor(); }}>
            <Icon name="close" />
          </button>
        </div>
        {#if pane.findReplaceOpen}
          <div class="find-row">
            <span class="find-spacer"></span>
            <input
              id="palim-find-replacement-{groupId}"
              class="field-input find-input find-replacement-input"
              type="text"
              placeholder="Replace"
              spellcheck="false"
              aria-label="Replace"
              bind:value={pane.findReplacement}
              onkeydown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void editor.replaceAll(pane.findQuery, pane.findReplacement);
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  editor.closeFind();
                  focusEditor();
                }
              }}
            />
            <button
              class="text-btn find-replace-all"
              disabled={!pane.findQuery || pane.matches.length === 0}
              onclick={() => void editor.replaceAll(pane.findQuery, pane.findReplacement)}
            >Replace all</button>
          </div>
        {/if}
      </div>
    {/if}

    {#if contextMenu && pane.stats}
      <div
        class="context-menu"
        role="menu"
        style:left="{contextMenu.x}px"
        style:top="{contextMenu.y}px"
      >
        <button class="menu-item" role="menuitem" disabled={!pane.selection} onclick={() => runContext(() => editor.cutSelection())}>
          <span class="menu-label">Cut</span><span class="menu-hint">{keyBindings.hintFor("cut")}</span>
        </button>
        <button class="menu-item" role="menuitem" disabled={!pane.selection} onclick={() => runContext(() => editor.copySelection())}>
          <span class="menu-label">Copy</span><span class="menu-hint">{keyBindings.hintFor("copy")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.paste())}>
          <span class="menu-label">Paste</span><span class="menu-hint">{keyBindings.hintFor("paste")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.selectAll())}>
          <span class="menu-label">Select All</span><span class="menu-hint">{keyBindings.hintFor("selectAll")}</span>
        </button>
        <div class="menu-separator"></div>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.goToDefinition())}>
          <span class="menu-label">Go to definition</span><span class="menu-hint">{keyBindings.hintFor("goToDefinition")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.showHover())}>
          <span class="menu-label">Hover</span><span class="menu-hint">{keyBindings.hintFor("hover")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.triggerCompletion())}>
          <span class="menu-label">Completion</span><span class="menu-hint">{keyBindings.hintFor("completion")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => { contextMenu = null; void editor.lsp.renameSymbol(); }}>
          <span class="menu-label">Rename symbol</span><span class="menu-hint">{keyBindings.hintFor("renameSymbol")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.lsp.findReferences())}>
          <span class="menu-label">Find references</span><span class="menu-hint">{keyBindings.hintFor("findReferences")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.lsp.showCodeActions())}>
          <span class="menu-label">Code actions</span><span class="menu-hint">{keyBindings.hintFor("codeActions")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => runContext(() => editor.lsp.showSignatureHelp())}>
          <span class="menu-label">Signature help</span><span class="menu-hint">{keyBindings.hintFor("signatureHelp")}</span>
        </button>
        {#if pane.selection}
          <button class="menu-item" role="menuitem" onclick={searchSelection}>
            <span class="menu-label">Search selection</span><span class="menu-hint">{keyBindings.hintFor("find")}</span>
          </button>
        {/if}
        <button class="menu-item" role="menuitem" onclick={() => { contextMenu = null; void editor.openFind().then(focusFindQuery); }}>
          <span class="menu-label">Find…</span><span class="menu-hint">{keyBindings.hintFor("find")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => { contextMenu = null; void editor.openFilter().then(focusFilterQuery); }}>
          <span class="menu-label">Filter lines…</span><span class="menu-hint">{keyBindings.hintFor("filterLines")}</span>
        </button>
        <button class="menu-item" role="menuitem" onclick={() => { contextMenu = null; void editor.openFind({ replace: true }).then(focusFindQuery); }}>
          <span class="menu-label">Replace…</span><span class="menu-hint">{keyBindings.hintFor("replace")}</span>
        </button>
      </div>
    {/if}
  {#if dropEdge}
    <div class="group-drop-indicator {dropEdge}" aria-hidden="true"></div>
  {/if}
</section>

{#if tabMenu}
  <ContextMenu
    x={tabMenu.x}
    y={tabMenu.y}
    items={tabMenu.items}
    onclose={() => (tabMenu = null)}
  />
{/if}
