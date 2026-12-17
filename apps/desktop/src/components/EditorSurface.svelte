<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { isSettingsPath } from "@palim/settings";
  import ContextMenu from "@/components/ContextMenu.svelte";
  import type { ContextMenuItem } from "@/components/ContextMenu.svelte";
  import Icon from "@/components/Icon.svelte";
  import ImageViewer from "@/components/ImageViewer.svelte";
  import {
    EDITOR_ID,
    FILTER_QUERY_ID,
    FIND_QUERY_ID,
    FIND_REPLACEMENT_ID,
    focusEditor,
    focusFilterQuery,
    focusFindQuery,
  } from "@/lib/dom";
  import { charLength, clamp } from "@/lib/format";
  import type { Pos } from "@/lib/format";
  import { highlightLines } from "@/lib/highlight";
  import { buildLineSegments } from "@/lib/segments";
  import type { SyntaxSpan } from "@/lib/segments";
  import { treeSitterLanguage } from "@/lib/treesitter";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";

  /* The editor sheet: tabs, breadcrumbs, and a virtualized window
   * of lines. Only the visible window is in the DOM; Svelte's
   * compiled each-block reuses row nodes by index as the window
   * slides, so scrolling touches text nodes, not structure. */

  const LINE_HEIGHT = 20;

  let editorEl: HTMLDivElement | undefined = $state(undefined);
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
    const path = editor.stats?.path ?? editor.stats?.name;
    const lines = [...editor.lines];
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
        action: () => void editor.closeDocument(doc.id),
      },
      {
        label: "Close Others",
        icon: "close",
        disabled: editor.docs.length < 2,
        action: () => void editor.closeOthers(doc.id),
      },
      {
        label: "Close Saved",
        icon: "close",
        action: () => void editor.closeSaved(),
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
        {
          label: "Reveal in File Manager",
          icon: "reveal",
          action: () => void editor.revealEntry(doc.path ?? ""),
        },
      );
    }
    tabMenu = { x: event.clientX, y: event.clientY, items };
  }

  function onTabDragStart(event: DragEvent, id: number): void {
    event.dataTransfer?.setData("application/x-palim-tab", String(id));
    if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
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
    const dragged = Number(event.dataTransfer?.getData("application/x-palim-tab"));
    const after = tabDrop?.after ?? false;
    tabDrop = null;
    if (!dragged || dragged === id) return;
    const ids = editor.docs.map((doc) => doc.id).filter((known) => known !== dragged);
    const at = ids.indexOf(id) + (after ? 1 : 0);
    ids.splice(at, 0, dragged);
    void editor.reorderTabs(ids);
  }

  const breadcrumbs = $derived.by((): string[] => {
    const path = editor.stats?.path;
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
    if (!editor.stats || editorHeight === 0) return null;
    const total = Math.max(1, editor.viewRows);
    const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
    const height = Math.max(28, (visible / total) * editorHeight);
    const maxTop = Math.max(1, total - visible);
    const top = clamp(
      (editor.topLine / maxTop) * (editorHeight - height),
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
    if (!editorEl || !editor.stats) return null;
    const rect = editorEl.getBoundingClientRect();
    const row =
      editor.topLine + Math.floor((event.clientY - rect.top - 6) / LINE_HEIGHT);
    const clampedRow = clamp(row, 0, Math.max(0, editor.viewRows - 1));
    const clampedLine =
      editor.rowLines[clampedRow - editor.topLine] ?? clampedRow;
    const text = editor.lines[clampedRow - editor.topLine] ?? "";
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
    if (editor.completion) return;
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
    if (!editor.stats) return;
    event.preventDefault();
    const pos = positionFromEvent(event);
    const sel = editor.selection;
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
    const row = editor.rowLines.indexOf(pos.line);
    const gutter = Math.max(
      58,
      String(editor.stats?.lines ?? 1).length * 8 + 22,
    );
    const diagnosticsOffset =
      editor.diagnostics.length > 0
        ? 22 + Math.min(4, editor.diagnostics.length) * 20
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
      void editor.runFind(editor.findQuery, true);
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
      void editor.applyFilter(editor.filterQuery);
    }, 300);
  }

  function onFilterKey(event: KeyboardEvent): void {
    if (event.key === "Enter") {
      event.preventDefault();
      if (filterTimer) clearTimeout(filterTimer);
      void editor.applyFilter(editor.filterQuery).then(focusEditor);
    } else if (event.key === "Escape") {
      event.preventDefault();
      void editor.closeFilter().then(focusEditor);
    }
  }

  function scrollbarJump(event: MouseEvent): void {
    if (!editor.stats) return;
    const track = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const ratio = clamp((event.clientY - track.top) / track.height, 0, 1);
    const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
    void editor.scrollTo(
      Math.floor(ratio * Math.max(0, editor.viewRows - visible)),
    );
  }

  /* Keep the caret on screen horizontally; reset per document. */
  $effect(() => {
    const id = editor.stats?.id ?? -1;
    if (id !== scrolledDocId) {
      scrolledDocId = id;
      scrollX = 0;
      return;
    }
    if (editorWidth === 0) return;
    const caretX = editor.cursor.column * measureCharWidth();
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
      editor.setViewportLines(Math.floor(el.clientHeight / LINE_HEIGHT));
    });
    observer.observe(el);
    const onWheel = (event: WheelEvent): void => {
      if (!editor.stats) return;
      event.preventDefault();
      if (event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
        const delta = event.shiftKey ? event.deltaY : event.deltaX;
        const longest = Math.max(
          0,
          ...editor.lines.map((line) => charLength(line)),
        );
        const maxX = Math.max(
          0,
          longest * measureCharWidth() - Math.max(0, editorWidth - 94),
        );
        scrollX = clamp(scrollX + delta, 0, maxX);
        return;
      }
      void editor.scrollBy(Math.sign(event.deltaY) * 3);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    const onMouseUp = (): void => {
      dragging = false;
      scrollbarDragging = false;
      editor.mouseUp();
    };
    const onWindowMouseMove = (event: MouseEvent): void => {
      if (scrollbarDragging) {
        const track = document
          .getElementById("palim-scrollbar")
          ?.getBoundingClientRect();
        if (track && editor.stats) {
          const ratio = clamp((event.clientY - track.top) / track.height, 0, 1);
          const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
          void editor.scrollTo(
            Math.floor(ratio * Math.max(0, editor.viewRows - visible)),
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

<section class="editor-column">
  <div class="card editor-card">
    <div class="tab-row">
      <div class="tabs" role="tablist">
        {#each editor.docs as doc (doc.id)}
          {@const active = Boolean(editor.stats && editor.stats.id === doc.id)}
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
            onclick={() => void editor.activateTab(doc.id).then(focusEditor)}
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
                void editor.closeDocument(doc.id);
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
          disabled={!editor.stats || editor.stats.undoDepth === 0}
          onclick={() => void editor.undo()}
        >
          <Icon name="undo" />
        </button>
        <button
          class="icon-btn small"
          title="Redo ({keyBindings.hintFor('redo')})"
          aria-label="Redo"
          disabled={!editor.stats || editor.stats.redoDepth === 0}
          onclick={() => void editor.redo()}
        >
          <Icon name="redo" />
        </button>
        <button
          class="icon-btn small"
          title="Save ({keyBindings.hintFor('save')})"
          aria-label="Save"
          disabled={!editor.stats || editor.isImage}
          onclick={() => void editor.save()}
        >
          <Icon name="save" />
        </button>
      </div>
    </div>

    {#if !editor.isImage}
      <div class="breadcrumbs" title={editor.stats?.path ?? undefined}>
        {#each breadcrumbs as part, index (index)}
          {#if index > 0}<span class="sep">›</span>{/if}
          <span class="crumb">{part}</span>
        {/each}
      </div>
    {/if}

    {#if editor.diagnostics.length > 0}
      <div class="diagnostics-bar" role="list" aria-label="Problems">
        {#each editor.diagnostics.slice(0, 4) as diagnostic (diagnostic.start + diagnostic.message)}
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
        {#if editor.diagnostics.length > 4}
          <span class="diagnostics-more">
            +{editor.diagnostics.length - 4} more
          </span>
        {/if}
      </div>
    {/if}

    {#if editor.isImage}
      <ImageViewer />
    {:else}
    <div class="editor-row">
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        id={EDITOR_ID}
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
          {#each editor.lines as text, index}
            {@const lineNo = editor.rowLines[index] ?? editor.topLine + index}
            <div class="line" class:current={lineNo === editor.cursor.line}>
              <span
                class="gutter"
                style:min-width="{Math.max(
                  58,
                  String(editor.stats?.lines ?? 1).length * 8 + 22,
                )}px"
              >
                {#if editor.diagnostics.some(
                  (d) => lineNo >= d.line && lineNo <= d.endLine,
                )}
                  <span
                    class="diagnostic-mark"
                    class:warning={editor.diagnostics.some(
                      (d) =>
                        d.severity === "warning" &&
                        lineNo >= d.line &&
                        lineNo <= d.endLine,
                    ) &&
                      !editor.diagnostics.some(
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
                  cursor: editor.cursor,
                  selection: editor.selection,
                  matches: editor.matches,
                  matchQuery: editor.matchQuery,
                  diagnostics: editor.diagnostics,
                  language:
                    editor.stats?.path && isSettingsPath(editor.stats.path)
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
        {#if !editor.stats}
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
            </div>
          </div>
        {/if}
      </div>

      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <div
        id="palim-scrollbar"
        class="scrollbar"
        title="Scroll"
        onmousedown={(event) => {
          scrollbarDragging = true;
          scrollbarJump(event);
        }}
      >
        {#if editor.stats}
          <div class="scroll-marks">
            {#each sampled(editor.matches, 400) as match}
              <div
                class="scroll-mark"
                style:top="{(match.line / editor.stats.lines) * editorHeight}px"
              ></div>
            {/each}
            {#each sampled(editor.diagnostics, 400) as diagnostic}
              <div
                class="scroll-mark diagnostic"
                class:warning={diagnostic.severity === "warning"}
                style:top="{(diagnostic.line / editor.stats.lines) *
                  editorHeight}px"
              ></div>
            {/each}
            <div
              class="scroll-mark cursor"
              style:top="{(editor.cursor.line / editor.stats.lines) *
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
    {#if editor.completion && editor.stats && !editor.isImage}
      {@const anchor = popupAnchor(editor.completion)}
      <div
        class="completion-popup"
        role="listbox"
        aria-label="Completions"
        style:top="{anchor.top}px"
        style:left="{anchor.left}px"
      >
        {#each editor.completion.items.slice(0, 12) as item, index}
          <button
            type="button"
            class="completion-row"
            class:selected={index === editor.completion.index}
            role="option"
            aria-selected={index === editor.completion.index}
            onmousedown={(event) => {
              event.preventDefault();
              if (editor.completion) editor.completion.index = index;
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
        {#if editor.completion.items.length > 12}
          <span class="completion-more">
            +{editor.completion.items.length - 12} more, keep typing to narrow
          </span>
        {/if}
      </div>
    {/if}

    {#if editor.hover && editor.stats && !editor.completion}
      {@const anchor = popupAnchor(editor.hover)}
      <div
        class="hover-popup"
        role="tooltip"
        style:top="{anchor.top}px"
        style:left="{anchor.left}px"
      >
        <pre>{editor.hover.text}</pre>
      </div>
    {/if}

  </div>
    {#if editor.filterOpen && editor.stats}
      <div class="find-bar" role="search" aria-label="Filter lines">
        <div class="find-row">
          <span class="find-spacer"></span>
          <input
            id={FILTER_QUERY_ID}
            class="field-input find-input"
            type="text"
            placeholder="Filter lines containing…"
            spellcheck="false"
            aria-label="Filter lines"
            bind:value={editor.filterQuery}
            oninput={onFilterInput}
            onkeydown={onFilterKey}
          />
          <span class="find-count" aria-live="polite">
            {editor.filterTotal !== null
              ? `${editor.filterTotal.toLocaleString()} of ${editor.stats.lines.toLocaleString()}`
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

    {#if editor.findOpen && editor.stats}
      <div class="find-bar" role="search" aria-label="Find in file">
        <div class="find-row">
          <button
            class="icon-btn small"
            title={editor.findReplaceOpen ? "Hide replace" : "Show replace"}
            aria-label="Toggle replace"
            onclick={() => (editor.findReplaceOpen = !editor.findReplaceOpen)}
          >{editor.findReplaceOpen ? "▾" : "▸"}</button>
          <input
            id={FIND_QUERY_ID}
            class="field-input find-input"
            type="text"
            placeholder="Find"
            spellcheck="false"
            aria-label="Find"
            bind:value={editor.findQuery}
            oninput={onFindInput}
            onkeydown={onFindKey}
          />
          <span class="find-count" aria-live="polite">
            {editor.findQuery
              ? editor.matches.length === 0
                ? "No results"
                : `${editor.currentMatch + 1} of ${editor.matches.length}`
              : ""}
          </span>
          <button class="icon-btn small" title="Previous match (Shift+Enter)" aria-label="Previous match" disabled={editor.matches.length === 0} onclick={() => void editor.findStep(-1)}>↑</button>
          <button class="icon-btn small" title="Next match (Enter)" aria-label="Next match" disabled={editor.matches.length === 0} onclick={() => void editor.findStep(1)}>↓</button>
          <button class="icon-btn small" title="Close (Esc)" aria-label="Close find" onclick={() => { editor.closeFind(); focusEditor(); }}>
            <Icon name="close" />
          </button>
        </div>
        {#if editor.findReplaceOpen}
          <div class="find-row">
            <span class="find-spacer"></span>
            <input
              id={FIND_REPLACEMENT_ID}
              class="field-input find-input"
              type="text"
              placeholder="Replace"
              spellcheck="false"
              aria-label="Replace"
              bind:value={editor.findReplacement}
              onkeydown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void editor.replaceAll(editor.findQuery, editor.findReplacement);
                } else if (event.key === "Escape") {
                  event.preventDefault();
                  editor.closeFind();
                  focusEditor();
                }
              }}
            />
            <button
              class="text-btn find-replace-all"
              disabled={!editor.findQuery || editor.matches.length === 0}
              onclick={() => void editor.replaceAll(editor.findQuery, editor.findReplacement)}
            >Replace all</button>
          </div>
        {/if}
      </div>
    {/if}

    {#if contextMenu && editor.stats}
      <div
        class="context-menu"
        role="menu"
        style:left="{contextMenu.x}px"
        style:top="{contextMenu.y}px"
      >
        <button class="menu-item" role="menuitem" disabled={!editor.selection} onclick={() => runContext(() => editor.cutSelection())}>
          <span class="menu-label">Cut</span><span class="menu-hint">{keyBindings.hintFor("cut")}</span>
        </button>
        <button class="menu-item" role="menuitem" disabled={!editor.selection} onclick={() => runContext(() => editor.copySelection())}>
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
        {#if editor.selection}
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
</section>

{#if tabMenu}
  <ContextMenu
    x={tabMenu.x}
    y={tabMenu.y}
    items={tabMenu.items}
    onclose={() => (tabMenu = null)}
  />
{/if}
