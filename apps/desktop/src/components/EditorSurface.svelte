<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { isSettingsPath } from "@palim/settings";
  import Icon from "@/components/Icon.svelte";
  import { EDITOR_ID, focusEditor } from "@/lib/dom";
  import { charLength, clamp } from "@/lib/format";
  import type { Pos } from "@/lib/format";
  import { buildLineSegments } from "@/lib/segments";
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
    const total = editor.stats.lines;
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
    const line =
      editor.topLine + Math.floor((event.clientY - rect.top - 6) / LINE_HEIGHT);
    const clampedLine = clamp(line, 0, editor.stats.lines - 1);
    const text = editor.lines[clampedLine - editor.topLine] ?? "";
    const column = Math.round(
      (event.clientX - rect.left - 70 + scrollX) / measureCharWidth(),
    );
    return {
      line: clampedLine,
      column: clamp(column, 0, charLength(text)),
    };
  }

  function onMouseDown(event: MouseEvent): void {
    const pos = positionFromEvent(event);
    if (!pos) return;
    dragging = true;
    void editor.mouseDown(pos, event.shiftKey);
    focusEditor();
  }

  function onMouseMove(event: MouseEvent): void {
    if (!dragging) return;
    const pos = positionFromEvent(event);
    if (pos) void editor.mouseDrag(pos);
  }

  function scrollbarJump(event: MouseEvent): void {
    if (!editor.stats) return;
    const track = (event.currentTarget as HTMLElement).getBoundingClientRect();
    const ratio = clamp((event.clientY - track.top) / track.height, 0, 1);
    const visible = Math.max(1, Math.floor(editorHeight / LINE_HEIGHT));
    void editor.scrollTo(
      Math.floor(ratio * Math.max(0, editor.stats.lines - visible)),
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
            Math.floor(ratio * Math.max(0, editor.stats.lines - visible)),
          );
        }
      }
    };
    window.addEventListener("mouseup", onMouseUp);
    window.addEventListener("mousemove", onWindowMouseMove);
    return () => {
      observer.disconnect();
      el.removeEventListener("wheel", onWheel);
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
            role="tab"
            aria-selected={active}
            title={doc.path ?? doc.name}
            tabindex="-1"
            onclick={() => void editor.activateTab(doc.id).then(focusEditor)}
            onkeydown={() => {}}
          >
            <Icon name="file" class="tab-icon" />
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
          disabled={!editor.stats}
          onclick={() => void editor.save()}
        >
          <Icon name="save" />
        </button>
      </div>
    </div>

    <div class="breadcrumbs" title={editor.stats?.path ?? undefined}>
      {#each breadcrumbs as part, index (index)}
        {#if index > 0}<span class="sep">›</span>{/if}
        <span class="crumb">{part}</span>
      {/each}
    </div>

    {#if editor.diagnostics.length > 0}
      <div class="diagnostics-bar" role="list" aria-label="Problems">
        {#each editor.diagnostics.slice(0, 4) as diagnostic (diagnostic.start + diagnostic.message)}
          <button
            type="button"
            class="diagnostic-row"
            class:warning={diagnostic.severity === "warning"}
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
      >
        <div class="lines">
          {#each editor.lines as text, index}
            {@const lineNo = editor.topLine + index}
            <div class="line" class:current={lineNo === editor.cursor.line}>
              <span class="gutter">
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
  </div>
</section>
