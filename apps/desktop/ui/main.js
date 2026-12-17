"use strict";
// Palim frontend: renders a virtualized window of lines fetched from
// the Rust core and sends edits as (line, column) operations. The
// document itself never lives in the webview.
const invoke = window.__TAURI__.core.invoke;
const LINE_HEIGHT = 20;
const state = {
  stats: null,
  topLine: 0,
  cursor: { line: 0, column: 0 },
  lines: [],
};
const editor = document.getElementById("editor");
const linesEl = document.getElementById("lines");
const statusEl = document.getElementById("status");

function visibleCount() {
  return Math.max(1, Math.floor(editor.clientHeight / LINE_HEIGHT));
}

function setStatus(text) {
  statusEl.textContent = text;
}

function refreshButtons() {
  const open = state.stats !== null;
  document.getElementById("save").disabled = !open;
  document.getElementById("undo").disabled = !open || !state.stats.can_undo;
  document.getElementById("redo").disabled = !open || !state.stats.can_redo;
}

async function refresh() {
  if (!state.stats) return;
  const count = visibleCount();
  if (state.cursor.line < state.topLine) state.topLine = state.cursor.line;
  if (state.cursor.line >= state.topLine + count) {
    state.topLine = state.cursor.line - count + 1;
  }
  state.lines = await invoke("get_lines", { start: state.topLine, count });
  render();
  refreshButtons();
  const s = state.stats;
  setStatus(
    `${s.path} - ${s.lines} lines, ${s.bytes} bytes${s.dirty ? ", unsaved (journaled)" : ""}` +
      (s.recovered_transactions > 0
        ? ` - recovered ${s.recovered_transactions} transaction(s)${s.torn_tail ? ", torn tail ignored" : ""}`
        : "") +
      ` - Ln ${state.cursor.line + 1}, Col ${state.cursor.column + 1}`,
  );
}

function render() {
  linesEl.textContent = "";
  state.lines.forEach((text, index) => {
    const lineNo = state.topLine + index;
    const row = document.createElement("div");
    row.className = "line";
    const gutter = document.createElement("span");
    gutter.className = "gutter";
    gutter.textContent = String(lineNo + 1);
    const body = document.createElement("span");
    body.className = "text";
    if (lineNo === state.cursor.line) {
      const chars = Array.from(text);
      const col = Math.min(state.cursor.column, chars.length);
      body.append(document.createTextNode(chars.slice(0, col).join("")));
      const caret = document.createElement("span");
      caret.className = "caret";
      caret.textContent = chars[col] || " ";
      body.append(caret);
      body.append(document.createTextNode(chars.slice(col + 1).join("")));
    } else {
      body.textContent = text || " ";
    }
    row.append(gutter, body);
    linesEl.append(row);
  });
}

async function applyStats(stats) {
  state.stats = stats;
  state.cursor.line = Math.min(state.cursor.line, Math.max(0, stats.lines - 1));
  await refresh();
}

async function insert(text) {
  const { line, column } = state.cursor;
  const stats = await invoke("insert_text", { line, column, text });
  if (text === "\n") {
    state.cursor = { line: line + 1, column: 0 };
  } else {
    state.cursor.column += Array.from(text).length;
  }
  await applyStats(stats);
}

async function backspace() {
  const { line, column } = state.cursor;
  if (column > 0) {
    const stats = await invoke("delete_range", {
      startLine: line, startColumn: column - 1, endLine: line, endColumn: column,
    });
    state.cursor.column -= 1;
    await applyStats(stats);
  } else if (line > 0) {
    const previous = await invoke("get_lines", { start: line - 1, count: 1 });
    const previousLength = Array.from(previous[0] || "").length;
    const stats = await invoke("delete_range", {
      startLine: line - 1, startColumn: previousLength, endLine: line, endColumn: 0,
    });
    state.cursor = { line: line - 1, column: previousLength };
    await applyStats(stats);
  }
}

async function deleteChar() {
  const { line, column } = state.cursor;
  const current = state.lines[line - state.topLine] || "";
  if (column < Array.from(current).length) {
    const stats = await invoke("delete_range", {
      startLine: line, startColumn: column, endLine: line, endColumn: column + 1,
    });
    await applyStats(stats);
  } else if (line + 1 < state.stats.lines) {
    const stats = await invoke("delete_range", {
      startLine: line, startColumn: column, endLine: line + 1, endColumn: 0,
    });
    await applyStats(stats);
  }
}

editor.addEventListener("keydown", async (event) => {
  if (!state.stats) return;
  const { line, column } = state.cursor;
  try {
    if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "s") {
      event.preventDefault();
      await applyStats(await invoke("save"));
    } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "z") {
      event.preventDefault();
      await applyStats(await invoke(event.shiftKey ? "redo" : "undo"));
    } else if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "y") {
      event.preventDefault();
      await applyStats(await invoke("redo"));
    } else if (event.key === "Enter") {
      event.preventDefault();
      await insert("\n");
    } else if (event.key === "Backspace") {
      event.preventDefault();
      await backspace();
    } else if (event.key === "Delete") {
      event.preventDefault();
      await deleteChar();
    } else if (event.key === "ArrowLeft") {
      event.preventDefault();
      state.cursor.column = Math.max(0, column - 1);
      await refresh();
    } else if (event.key === "ArrowRight") {
      event.preventDefault();
      state.cursor.column = column + 1;
      await refresh();
    } else if (event.key === "ArrowUp") {
      event.preventDefault();
      state.cursor.line = Math.max(0, line - 1);
      await refresh();
    } else if (event.key === "ArrowDown") {
      event.preventDefault();
      state.cursor.line = Math.min(state.stats.lines - 1, line + 1);
      await refresh();
    } else if (event.key === "Home") {
      event.preventDefault();
      state.cursor.column = 0;
      await refresh();
    } else if (event.key === "End") {
      event.preventDefault();
      const current = state.lines[line - state.topLine] || "";
      state.cursor.column = Array.from(current).length;
      await refresh();
    } else if (event.key === "PageDown") {
      event.preventDefault();
      state.cursor.line = Math.min(state.stats.lines - 1, line + visibleCount());
      await refresh();
    } else if (event.key === "PageUp") {
      event.preventDefault();
      state.cursor.line = Math.max(0, line - visibleCount());
      await refresh();
    } else if (event.key === "Tab") {
      event.preventDefault();
      await insert("    ");
    } else if (event.key.length === 1 && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      await insert(event.key);
    }
  } catch (error) {
    setStatus(String(error));
  }
});

editor.addEventListener("wheel", async (event) => {
  if (!state.stats) return;
  event.preventDefault();
  const delta = Math.sign(event.deltaY) * 3;
  state.topLine = Math.max(
    0,
    Math.min(state.stats.lines - 1, state.topLine + delta),
  );
  state.cursor.line = Math.max(state.topLine, Math.min(state.cursor.line, state.topLine + visibleCount() - 1));
  await refresh();
}, { passive: false });

editor.addEventListener("click", async (event) => {
  if (!state.stats) return;
  const rect = editor.getBoundingClientRect();
  const line = state.topLine + Math.floor((event.clientY - rect.top - 8) / LINE_HEIGHT);
  state.cursor.line = Math.max(0, Math.min(state.stats.lines - 1, line));
  const text = state.lines[state.cursor.line - state.topLine] || "";
  const canvas = document.createElement("canvas").getContext("2d");
  canvas.font = "14px ui-monospace, monospace";
  const charWidth = canvas.measureText("M").width || 8;
  const column = Math.round((event.clientX - rect.left - 64) / charWidth);
  state.cursor.column = Math.max(0, Math.min(Array.from(text).length, column));
  editor.focus();
  await refresh();
});

document.getElementById("open").addEventListener("click", async () => {
  const path = document.getElementById("path").value.trim();
  if (!path) return;
  try {
    state.cursor = { line: 0, column: 0 };
    state.topLine = 0;
    await applyStats(await invoke("open_document", { path }));
    editor.focus();
  } catch (error) {
    setStatus(String(error));
  }
});
document.getElementById("save").addEventListener("click", async () => {
  await applyStats(await invoke("save"));
});
document.getElementById("undo").addEventListener("click", async () => {
  await applyStats(await invoke("undo"));
});
document.getElementById("redo").addEventListener("click", async () => {
  await applyStats(await invoke("redo"));
});
document.getElementById("query").addEventListener("change", async (event) => {
  const query = event.target.value;
  const result = document.getElementById("find-result");
  if (!state.stats || !query) {
    result.textContent = "";
    return;
  }
  const found = await invoke("find", { query });
  result.textContent = `${found.length} match(es)`;
});
window.addEventListener("resize", () => refresh());
