"use strict";
/* Palim frontend.
 *
 * The document never lives in the webview when running under Tauri:
 * the Rust core owns the piece table, journal, and undo history, and
 * this file renders a virtualized window of lines fetched per frame.
 *
 * When the same frontend is opened in a plain browser (the in-chat
 * preview), there is no Tauri bridge, so an in-memory backend with
 * the same interface serves a seeded document. Editing, undo, find,
 * and tabs behave identically; only durability differs, and the
 * status bar says so. */

const LINE_HEIGHT = 20;
const FIND_LIMIT = 1000;
const hasTauri = Boolean(window.__TAURI__ && window.__TAURI__.core);

/* ------------------------------------------------------------------ */
/* Backends                                                            */
/* ------------------------------------------------------------------ */

const tauriBackend = {
  kind: "tauri",
  invoke: (command, args) => window.__TAURI__.core.invoke(command, args),
  open: (path) => tauriBackend.invoke("open_document", { path }),
  getLines: (start, count) => tauriBackend.invoke("get_lines", { start, count }),
  insert: (line, column, text) =>
    tauriBackend.invoke("insert_text", { line, column, text }),
  deleteRange: (startLine, startColumn, endLine, endColumn) =>
    tauriBackend.invoke("delete_range", { startLine, startColumn, endLine, endColumn }),
  undo: () => tauriBackend.invoke("undo"),
  redo: () => tauriBackend.invoke("redo"),
  save: () => tauriBackend.invoke("save"),
  find: (query) => tauriBackend.invoke("find", { query }),
};

const SAMPLE_DOCS = [
  {
    name: "welcome.md",
    path: "palim/welcome.md",
    text: [
      "# Palim",
      "",
      "Text that is never lost. Every edit is written to a",
      "write-ahead journal and synced before it applies, so",
      "unsaved work survives a crash and undo history outlives",
      "the process.",
      "",
      "## Try it",
      "",
      "- Click anywhere and type. The journal pill tracks",
      "  unsaved state; the Layers panel draws history as",
      "  strata, one sheet per layer of edits.",
      "- Ctrl+K opens the command palette: every action,",
      "  file, and heading in one place.",
      "- Esc enters Normal mode (hjkl, w, b, gg, G, v, x, u).",
      "  Space opens a key menu that teaches the bindings.",
      "  i returns to Insert. Typing works by default.",
      "",
      "## Design",
      "",
      "The document is a piece table over a memory-mapped",
      "original. Opening a huge file does not load it into",
      "RAM, and the webview only ever holds the visible",
      "window of lines.",
      "",
      "```rust",
      "let mut document = Document::open(path)?;",
      "document.insert(offset, \"hello\")?; // journaled first",
      "document.save()?;                   // atomic replace",
      "```",
      "",
      "## Status",
      "",
      "This preview runs the real frontend against an",
      "in-memory document. The desktop build swaps in the",
      "Rust core; nothing else changes.",
      "",
    ].join("\n"),
  },
  {
    name: "incident.sql",
    path: "palim/incident.sql",
    text: [
      "-- Incident window: error rate by service, last hour.",
      "SELECT service,",
      "       status,",
      "       count(*)              AS requests,",
      "       percentile_cont(0.95)",
      "         WITHIN GROUP (ORDER BY latency_ms) AS p95_ms",
      "FROM   access_log",
      "WHERE  ts >= now() - interval '1 hour'",
      "  AND  status >= 500",
      "GROUP  BY service, status",
      "ORDER  BY requests DESC",
      "LIMIT  50;",
      "",
      "-- Traces that crossed more than two services.",
      "SELECT trace_id, count(DISTINCT service) AS hops",
      "FROM   spans",
      "WHERE  started_at >= '2026-12-17 20:00:00+07'",
      "GROUP  BY trace_id",
      "HAVING count(DISTINCT service) > 2;",
      "",
    ].join("\n"),
  },
];

/* In-memory backend for the browser preview. Same interface and
 * stats shape as the Tauri commands. */
function createMemoryBackend() {
  const docs = SAMPLE_DOCS.map((seed) => ({
    name: seed.name,
    path: seed.path,
    lines: seed.text.split("\n"),
    undoStack: [],
    redoStack: [],
    dirty: false,
  }));
  let active = docs[0];

  const stats = () => ({
    path: active.path,
    bytes: active.lines.join("\n").length,
    lines: active.lines.length,
    dirty: active.dirty,
    recovered_transactions: 0,
    torn_tail: false,
    can_undo: active.undoStack.length > 0,
    can_redo: active.redoStack.length > 0,
  });
  const snapshot = () => {
    active.undoStack.push(active.lines.slice());
    if (active.undoStack.length > 200) active.undoStack.shift();
    active.redoStack.length = 0;
    active.dirty = true;
  };
  const chars = (line) => Array.from(active.lines[line] || "");

  return {
    kind: "memory",
    docs,
    activate(name) {
      const found = docs.find((doc) => doc.name === name);
      if (found) active = found;
      return stats();
    },
    async open(path) {
      const name = path.split(/[\\/]/).pop() || path;
      let doc = docs.find((entry) => entry.path === path);
      if (!doc) {
        doc = {
          name,
          path,
          lines: [""],
          undoStack: [],
          redoStack: [],
          dirty: false,
        };
        docs.push(doc);
      }
      active = doc;
      return stats();
    },
    async getLines(start, count) {
      return active.lines.slice(start, start + count);
    },
    async insert(line, column, text) {
      snapshot();
      const parts = text.split("\n");
      const current = chars(line);
      const before = current.slice(0, column).join("");
      const after = current.slice(column).join("");
      if (parts.length === 1) {
        active.lines[line] = before + text + after;
      } else {
        const replacement = parts.map((part, index) => {
          if (index === 0) return before + part;
          if (index === parts.length - 1) return part + after;
          return part;
        });
        active.lines.splice(line, 1, ...replacement);
      }
      return stats();
    },
    async deleteRange(startLine, startColumn, endLine, endColumn) {
      snapshot();
      const head = chars(startLine).slice(0, startColumn).join("");
      const tail = chars(endLine).slice(endColumn).join("");
      active.lines.splice(startLine, endLine - startLine + 1, head + tail);
      return stats();
    },
    async undo() {
      const previous = active.undoStack.pop();
      if (previous) {
        active.redoStack.push(active.lines.slice());
        active.lines = previous;
        active.dirty = true;
      }
      return stats();
    },
    async redo() {
      const next = active.redoStack.pop();
      if (next) {
        active.undoStack.push(active.lines.slice());
        active.lines = next;
        active.dirty = true;
      }
      return stats();
    },
    async save() {
      active.dirty = false;
      return stats();
    },
    async find(query) {
      const matches = [];
      if (!query) return matches;
      active.lines.forEach((text, line) => {
        let from = 0;
        for (;;) {
          const at = text.indexOf(query, from);
          if (at === -1 || matches.length >= FIND_LIMIT) break;
          matches.push({
            line,
            column: Array.from(text.slice(0, at)).length,
            offset: at,
          });
          from = at + Math.max(1, query.length);
        }
      });
      return matches;
    },
  };
}

const backend = hasTauri ? tauriBackend : createMemoryBackend();

/* ------------------------------------------------------------------ */
/* State                                                               */
/* ------------------------------------------------------------------ */

const state = {
  stats: null,
  topLine: 0,
  cursor: { line: 0, column: 0 },
  anchor: null, // selection anchor {line, column} or null
  lines: [],
  changedLines: new Set(),
  matches: [],
  matchQuery: "",
  panel: "project",
  leftOpen: true,
  rightOpen: false,
  bottomOpen: false,
  outline: [],
  mode: "insert", // "insert" types; "normal" is modal, Esc/i switch
  pendingG: false,
  spacePending: false,
  selecting: false,
};

const $ = (id) => document.getElementById(id);
const editor = $("editor");
const linesEl = $("lines");

function visibleCount() {
  return Math.max(1, Math.floor(editor.clientHeight / LINE_HEIGHT));
}
function fileName(path) {
  return (path || "").split(/[\\/]/).pop() || path || "";
}
function clampCursor() {
  if (!state.stats) return;
  state.cursor.line = Math.max(0, Math.min(state.stats.lines - 1, state.cursor.line));
  const text = state.lines[state.cursor.line - state.topLine] || "";
  state.cursor.column = Math.max(
    0,
    Math.min(Array.from(text).length, state.cursor.column),
  );
}
function selectionRange() {
  if (!state.anchor) return null;
  const a = state.anchor;
  const b = state.cursor;
  if (a.line === b.line && a.column === b.column) return null;
  const before =
    a.line < b.line || (a.line === b.line && a.column < b.column) ? a : b;
  const after = before === a ? b : a;
  return { start: before, end: after };
}

/* ------------------------------------------------------------------ */
/* Output log                                                          */
/* ------------------------------------------------------------------ */

function log(message, kind = "") {
  const el = $("output-log");
  const row = document.createElement("div");
  row.className = `output-line ${kind}`;
  const time = document.createElement("span");
  time.className = "time";
  time.textContent = new Date().toLocaleTimeString("en-GB") + "  ";
  row.append(time, document.createTextNode(message));
  el.append(row);
  el.scrollTop = el.scrollHeight;
}

/* ------------------------------------------------------------------ */
/* Syntax tinting (display only; the document is plain text)           */
/* ------------------------------------------------------------------ */

const KEYWORDS = new Set(
  (
    "fn let mut pub struct enum impl trait match if else for while loop return " +
    "const static ref move type where async await crate mod use self Self super " +
    "SELECT FROM WHERE GROUP BY ORDER LIMIT HAVING JOIN LEFT RIGHT INNER OUTER ON " +
    "AS AND OR NOT NULL INSERT INTO VALUES UPDATE DELETE CREATE TABLE INDEX " +
    "DISTINCT COUNT interval now true false"
  ).split(/\s+/),
);

function tokenize(text) {
  const tokens = [];
  const pattern =
    /(\/\/.*$|--.*$|#.*$)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|\b(\d[\d_]*(?:\.\d+)?)\b|([A-Za-z_][A-Za-z0-9_]*)|(\s+)|(.)/g;
  let match;
  while ((match = pattern.exec(text)) !== null) {
    const [whole, comment, string, number, word] = match;
    let cls = "";
    if (comment) cls = "syn-comment";
    else if (string) cls = "syn-string";
    else if (number) cls = "syn-number";
    else if (word && KEYWORDS.has(word)) cls = "syn-keyword";
    else if (/^[^\w\s]$/.test(whole)) cls = "syn-punct";
    tokens.push({ text: whole, cls });
    if (whole.length === 0) pattern.lastIndex += 1;
  }
  return tokens;
}

/* Render one line body with tinting, selection, find matches, and
 * the caret spliced in at the cursor column. */
function renderLineBody(text, lineNo) {
  const body = document.createElement("span");
  body.className = "text";
  const chars = Array.from(text);
  const isHeading = /^#{1,6}\s/.test(text);
  const sel = selectionRange();
  const lineMatches = state.matchQuery
    ? state.matches.filter((m) => m.line === lineNo)
    : [];

  const classAt = (col) => {
    const classes = [];
    if (isHeading) classes.push("syn-heading");
    if (
      sel &&
      ((lineNo > sel.start.line && lineNo < sel.end.line) ||
        (lineNo === sel.start.line &&
          lineNo === sel.end.line &&
          col >= sel.start.column &&
          col < sel.end.column) ||
        (lineNo === sel.start.line && lineNo < sel.end.line && col >= sel.start.column) ||
        (lineNo === sel.end.line && lineNo > sel.start.line && col < sel.end.column))
    ) {
      classes.push("sel");
    }
    const queryLength = Array.from(state.matchQuery).length;
    if (
      lineMatches.some((m) => col >= m.column && col < m.column + queryLength)
    ) {
      classes.push("match");
    }
    return classes;
  };

  // Per-character syntax class from the tokenizer.
  const synClass = new Array(chars.length).fill("");
  if (!isHeading) {
    let col = 0;
    for (const token of tokenize(text)) {
      const length = Array.from(token.text).length;
      for (let i = 0; i < length && col + i < chars.length; i += 1) {
        synClass[col + i] = token.cls;
      }
      col += length;
    }
  }

  const caretAt =
    lineNo === state.cursor.line ? Math.min(state.cursor.column, chars.length) : -1;
  let run = "";
  let runClass = null;
  const flush = () => {
    if (!run) return;
    const span = document.createElement("span");
    if (runClass) span.className = runClass;
    span.textContent = run;
    body.append(span);
    run = "";
  };
  for (let col = 0; col <= chars.length; col += 1) {
    if (col === caretAt) {
      flush();
      const caret = document.createElement("span");
      caret.className = "caret";
      body.append(caret);
      runClass = null;
    }
    if (col === chars.length) break;
    const cls = [synClass[col], ...classAt(col)].filter(Boolean).join(" ");
    if (cls !== runClass) {
      flush();
      runClass = cls;
    }
    run += chars[col];
  }
  flush();
  if (chars.length === 0 && caretAt !== 0) body.textContent = " ";
  return body;
}

/* ------------------------------------------------------------------ */
/* Rendering                                                           */
/* ------------------------------------------------------------------ */

function renderLines() {
  linesEl.textContent = "";
  state.lines.forEach((text, index) => {
    const lineNo = state.topLine + index;
    const row = document.createElement("div");
    row.className = "line" + (lineNo === state.cursor.line ? " current" : "");
    const gutter = document.createElement("span");
    gutter.className = "gutter";
    if (state.changedLines.has(lineNo)) {
      const mark = document.createElement("span");
      mark.className = "change-mark";
      gutter.append(mark);
    }
    gutter.append(document.createTextNode(String(lineNo + 1)));
    row.append(gutter, renderLineBody(text, lineNo));
    linesEl.append(row);
  });
  $("welcome").hidden = Boolean(state.stats);
  renderScrollbar();
}

function renderScrollbar() {
  const track = $("scrollbar");
  const thumb = $("scroll-thumb");
  const marks = $("scroll-marks");
  if (!state.stats || state.stats.lines === 0) {
    thumb.style.display = "none";
    marks.textContent = "";
    return;
  }
  thumb.style.display = "";
  const height = track.clientHeight;
  const total = state.stats.lines;
  const visible = visibleCount();
  const thumbHeight = Math.max(28, (visible / total) * height);
  const maxTop = Math.max(1, total - visible);
  const thumbTop = (state.topLine / maxTop) * (height - thumbHeight);
  thumb.style.height = `${thumbHeight}px`;
  thumb.style.top = `${Math.max(0, Math.min(height - thumbHeight, thumbTop))}px`;
  marks.textContent = "";
  for (const match of state.matches.slice(0, 400)) {
    const mark = document.createElement("div");
    mark.className = "scroll-mark";
    mark.style.top = `${(match.line / total) * height}px`;
    marks.append(mark);
  }
  const cursorMark = document.createElement("div");
  cursorMark.className = "scroll-mark cursor";
  cursorMark.style.top = `${(state.cursor.line / total) * height}px`;
  marks.append(cursorMark);
}

function renderTabs() {
  const tabs = $("tabs");
  tabs.textContent = "";
  const names =
    backend.kind === "memory"
      ? backend.docs.map((doc) => doc.name)
      : state.stats
        ? [fileName(state.stats.path)]
        : [];
  for (const name of names) {
    const active = state.stats && fileName(state.stats.path) === name;
    const tab = document.createElement("div");
    tab.className = "tab" + (active ? " active" : "");
    tab.setAttribute("role", "tab");
    tab.innerHTML =
      '<svg class="tab-icon" viewBox="0 0 16 16"><path d="M4 1.5h5.5L12.5 4.5v10h-8.5Z M9.5 1.5v3h3"/></svg>';
    const label = document.createElement("span");
    label.textContent = name;
    tab.append(label);
    if (active && state.stats.dirty) {
      const dot = document.createElement("span");
      dot.className = "dirty-dot";
      dot.title = "Unsaved (journaled)";
      tab.append(dot);
    } else {
      const close = document.createElement("button");
      close.className = "tab-close";
      close.title = "Close";
      close.innerHTML = '<svg viewBox="0 0 16 16"><path d="m4 4 8 8M12 4l-8 8"/></svg>';
      close.addEventListener("click", (event) => {
        event.stopPropagation();
        closeDocument(name);
      });
      tab.append(close);
    }
    tab.addEventListener("click", () => activateTab(name));
    tabs.append(tab);
  }
}

function renderBreadcrumbs() {
  const el = $("breadcrumbs");
  el.textContent = "";
  if (!state.stats) return;
  const parts = state.stats.path.split(/[\\/]/).filter(Boolean);
  parts.forEach((part, index) => {
    if (index > 0) {
      const sep = document.createElement("span");
      sep.className = "sep";
      sep.textContent = "›";
      el.append(sep);
    }
    const crumb = document.createElement("span");
    crumb.className = "crumb" + (index === parts.length - 1 ? " current" : "");
    crumb.textContent = part;
    el.append(crumb);
  });
  const heading = [...state.outline]
    .reverse()
    .find((entry) => entry.line <= state.cursor.line);
  if (heading) {
    const sep = document.createElement("span");
    sep.className = "sep";
    sep.textContent = "›";
    const crumb = document.createElement("span");
    crumb.className = "crumb";
    crumb.textContent = heading.label;
    el.append(sep, crumb);
  }
}

function treeRow(label, { depth = 0, dir = false, selected = false, meta = "" } = {}) {
  const row = document.createElement("div");
  row.className = "tree-row" + (selected ? " selected" : "");
  row.style.paddingLeft = `${6 + depth * 14}px`;
  const twisty = document.createElement("span");
  twisty.className = "twisty";
  twisty.textContent = dir ? "▾" : "";
  const icon = document.createElement("span");
  icon.innerHTML = dir
    ? '<svg class="node-icon dir" viewBox="0 0 16 16"><path d="M1.5 4.5a1 1 0 0 1 1-1h3l1.5 2h6.5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1h-11a1 1 0 0 1-1-1Z"/></svg>'
    : '<svg class="node-icon file" viewBox="0 0 16 16"><path d="M4 1.5h5.5L12.5 4.5v10h-8.5Z M9.5 1.5v3h3"/></svg>';
  const text = document.createElement("span");
  text.textContent = label;
  row.append(twisty, icon, text);
  if (meta) {
    const metaEl = document.createElement("span");
    metaEl.className = "node-meta";
    metaEl.textContent = meta;
    row.append(metaEl);
  }
  return row;
}

function renderProject() {
  const tree = $("project-tree");
  tree.textContent = "";
  tree.append(treeRow("palim", { dir: true }));
  if (backend.kind === "memory") {
    for (const doc of backend.docs) {
      const row = treeRow(doc.name, {
        depth: 1,
        selected: Boolean(state.stats) && fileName(state.stats.path) === doc.name,
        meta: doc.dirty ? "●" : "",
      });
      row.addEventListener("click", () => activateTab(doc.name));
      tree.append(row);
    }
  } else if (state.stats) {
    tree.append(
      treeRow(fileName(state.stats.path), { depth: 1, selected: true }),
    );
  } else {
    tree.append(treeRow("No document open", { depth: 1 }));
  }

  const props = $("doc-props");
  props.textContent = "";
  const rows = state.stats
    ? [
        ["Path", state.stats.path],
        ["Lines", state.stats.lines.toLocaleString()],
        ["Bytes", state.stats.bytes.toLocaleString()],
        ["State", state.stats.dirty ? "Unsaved (journaled)" : "Saved"],
        ["Backend", backend.kind === "tauri" ? "Rust core" : "In-memory preview"],
      ]
    : [["State", "No document open"]];
  for (const [key, value] of rows) {
    const dt = document.createElement("dt");
    dt.textContent = key;
    const dd = document.createElement("dd");
    dd.textContent = value;
    dd.title = value;
    props.append(dt, dd);
  }

  const journal = $("journal-props");
  journal.textContent = "";
  const journalRows = state.stats
    ? [
        ["Recovered", String(state.stats.recovered_transactions)],
        ["Torn tail", state.stats.torn_tail ? "Ignored" : "None"],
        ["Undo", state.stats.can_undo ? "Available" : "Empty"],
        ["Redo", state.stats.can_redo ? "Available" : "Empty"],
        [
          "Durability",
          backend.kind === "tauri" ? "Journal + sync" : "Preview only",
        ],
      ]
    : [["State", "No document open"]];
  for (const [key, value] of journalRows) {
    const dt = document.createElement("dt");
    dt.textContent = key;
    const dd = document.createElement("dd");
    dd.textContent = value;
    journal.append(dt, dd);
  }

  /* History as strata: newest layer on top. */
  const strata = $("strata");
  strata.textContent = "";
  const layer = (cls, text) => {
    const el = document.createElement("div");
    el.className = `stratum ${cls}`;
    el.textContent = text;
    strata.append(el);
  };
  if (!state.stats) {
    layer("empty", "no document");
  } else {
    layer(
      "top",
      state.stats.dirty ? "unsaved edits (journaled)" : "saved sheet",
    );
    layer(
      state.stats.can_undo ? "mid" : "empty",
      state.stats.can_undo ? "undo history" : "undo history empty",
    );
    layer(
      state.stats.recovered_transactions > 0 ? "low" : "empty",
      state.stats.recovered_transactions > 0
        ? `recovered ${state.stats.recovered_transactions} layer(s)`
        : "original",
    );
  }
}

function renderOutline() {
  const el = $("outline");
  el.textContent = "";
  if (!state.outline.length) {
    const note = document.createElement("div");
    note.className = "panel-note";
    note.textContent = "No headings or definitions in the first 1,000 lines.";
    el.append(note);
    return;
  }
  for (const entry of state.outline) {
    const row = document.createElement("div");
    row.className = "outline-row";
    row.style.paddingLeft = `${6 + (entry.level - 1) * 14}px`;
    const kind = document.createElement("span");
    kind.className = "kind";
    kind.textContent = entry.kind;
    const label = document.createElement("span");
    label.className = "label";
    label.textContent = entry.label;
    const where = document.createElement("span");
    where.className = "where";
    where.textContent = entry.line + 1;
    row.append(kind, label, where);
    row.addEventListener("click", async () => {
      state.cursor = { line: entry.line, column: 0 };
      state.anchor = null;
      await refresh(true);
      editor.focus();
    });
    el.append(row);
  }
}

async function refreshOutline() {
  state.outline = [];
  if (!state.stats) return;
  const head = await backend.getLines(0, Math.min(1000, state.stats.lines));
  head.forEach((text, line) => {
    const heading = text.match(/^(#{1,6})\s+(.*)$/);
    if (heading) {
      state.outline.push({
        line,
        level: heading[1].length,
        kind: "§",
        label: heading[2],
      });
      return;
    }
    const definition = text.match(
      /^\s*(?:pub\s+)?(?:fn|struct|enum|trait|impl)\s+([A-Za-z_][A-Za-z0-9_]*)/,
    );
    if (definition) {
      state.outline.push({ line, level: 1, kind: "ƒ", label: definition[1] });
    }
  });
}

function renderStatus() {
  const pill = $("journal-pill");
  const left = $("status-left");
  const right = $("status-right");
  left.textContent = "";
  right.textContent = "";
  const item = (parent, text, cls = "") => {
    const span = document.createElement("span");
    span.className = `status-item ${cls}`;
    span.textContent = text;
    parent.append(span);
    return span;
  };
  if (!state.stats) {
    pill.textContent = "journal idle";
    pill.className = "pill";
    item(left, backend.kind === "tauri" ? "Rust core" : "Web preview");
    $("status-message").textContent = "Open a file to begin.";
    return;
  }
  const s = state.stats;
  pill.textContent = s.dirty ? "journal unsaved" : "journal saved";
  pill.className = `pill ${s.dirty ? "dirty" : "saved"}`;
  item(left, backend.kind === "tauri" ? "Rust core" : "Web preview", "accent");
  if (s.recovered_transactions > 0) {
    item(
      left,
      `recovered ${s.recovered_transactions}${s.torn_tail ? " (torn tail ignored)" : ""}`,
      "warn",
    );
  }
  item(left, s.dirty ? "● unsaved" : "saved");
  $("status-message").textContent = s.path;
  item(right, `Ln ${state.cursor.line + 1}, Col ${state.cursor.column + 1}`);
  item(right, "Spaces: 4");
  item(right, "UTF-8");
  item(right, "LF");
  item(right, `${s.lines.toLocaleString()} lines`);
}

function renderChrome() {
  const open = Boolean(state.stats);
  $("save").disabled = !open;
  $("undo").disabled = !open || !state.stats.can_undo;
  $("redo").disabled = !open || !state.stats.can_redo;
  renderTabs();
  renderBreadcrumbs();
  renderProject();
  renderOutline();
  renderStatus();
}

async function refresh(recenter = false) {
  if (!state.stats) {
    state.lines = [];
    renderLines();
    renderChrome();
    return;
  }
  const count = visibleCount();
  if (recenter) {
    state.topLine = Math.max(0, state.cursor.line - Math.floor(count / 3));
  }
  if (state.cursor.line < state.topLine) state.topLine = state.cursor.line;
  if (state.cursor.line >= state.topLine + count) {
    state.topLine = state.cursor.line - count + 1;
  }
  state.topLine = Math.max(
    0,
    Math.min(Math.max(0, state.stats.lines - 1), state.topLine),
  );
  state.lines = await backend.getLines(state.topLine, count);
  clampCursor();
  renderLines();
  renderChrome();
}

async function applyStats(stats, { outline = false } = {}) {
  state.stats = stats;
  if (outline) await refreshOutline();
  await refresh();
}

/* ------------------------------------------------------------------ */
/* Editing                                                             */
/* ------------------------------------------------------------------ */

async function insertText(text) {
  const sel = selectionRange();
  if (sel) {
    await backend.deleteRange(
      sel.start.line,
      sel.start.column,
      sel.end.line,
      sel.end.column,
    );
    state.cursor = { ...sel.start };
    state.anchor = null;
  }
  const { line, column } = state.cursor;
  const stats = await backend.insert(line, column, text);
  state.changedLines.add(line);
  const parts = text.split("\n");
  if (parts.length > 1) {
    state.cursor = {
      line: line + parts.length - 1,
      column: Array.from(parts[parts.length - 1]).length,
    };
  } else {
    state.cursor.column += Array.from(text).length;
  }
  await applyStats(stats);
}

async function backspace() {
  const sel = selectionRange();
  if (sel) {
    const stats = await backend.deleteRange(
      sel.start.line,
      sel.start.column,
      sel.end.line,
      sel.end.column,
    );
    state.cursor = { ...sel.start };
    state.anchor = null;
    await applyStats(stats);
    return;
  }
  const { line, column } = state.cursor;
  if (column > 0) {
    const stats = await backend.deleteRange(line, column - 1, line, column);
    state.cursor.column -= 1;
    state.changedLines.add(line);
    await applyStats(stats);
  } else if (line > 0) {
    const previous = await backend.getLines(line - 1, 1);
    const previousLength = Array.from(previous[0] || "").length;
    const stats = await backend.deleteRange(line - 1, previousLength, line, 0);
    state.cursor = { line: line - 1, column: previousLength };
    await applyStats(stats);
  }
}

async function deleteChar() {
  const sel = selectionRange();
  if (sel) {
    await backspace();
    return;
  }
  const { line, column } = state.cursor;
  const current = state.lines[line - state.topLine] || "";
  if (column < Array.from(current).length) {
    const stats = await backend.deleteRange(line, column, line, column + 1);
    state.changedLines.add(line);
    await applyStats(stats);
  } else if (line + 1 < state.stats.lines) {
    const stats = await backend.deleteRange(line, column, line + 1, 0);
    await applyStats(stats);
  }
}

async function selectedText() {
  const sel = selectionRange();
  if (!sel) return "";
  const lines = await backend.getLines(
    sel.start.line,
    sel.end.line - sel.start.line + 1,
  );
  if (lines.length === 1) {
    return Array.from(lines[0])
      .slice(sel.start.column, sel.end.column)
      .join("");
  }
  const head = Array.from(lines[0]).slice(sel.start.column).join("");
  const tail = Array.from(lines[lines.length - 1])
    .slice(0, sel.end.column)
    .join("");
  return [head, ...lines.slice(1, -1), tail].join("\n");
}

function moveCursor(line, column, extend) {
  if (extend && !state.anchor) state.anchor = { ...state.cursor };
  if (!extend) state.anchor = null;
  state.cursor = { line, column };
}

/* Serialize edits: each keystroke awaits the backend, and two
 * handlers racing on the same cursor would insert out of order. */
let opQueue = Promise.resolve();
function enqueue(operation) {
  opQueue = opQueue.then(operation, operation);
  return opQueue;
}

editor.addEventListener("keydown", (event) => {
  if (!state.stats) return;
  const handled =
    event.ctrlKey || event.metaKey ||
    ["Enter", "Backspace", "Delete", "Tab", "Home", "End", "Escape",
     "PageDown", "PageUp"].includes(event.key) ||
    event.key.startsWith("Arrow") || event.key.length === 1;
  if (!handled) return;
  event.preventDefault();
  enqueue(() => handleKey(event));
});

function setMode(mode) {
  state.mode = mode;
  state.pendingG = false;
  state.spacePending = false;
  if (mode === "insert") {
    state.selecting = false;
    $("key-menu").hidden = true;
  }
  document.body.dataset.mode = mode;
  $("mode-pill").textContent = mode.toUpperCase();
  $("status-mode").textContent = mode.toUpperCase();
  renderLines();
}

async function wordMove(direction) {
  const lines = await backend.getLines(0, state.stats.lines);
  const flat = [];
  lines.forEach((text, line) => {
    Array.from(text).forEach((ch, column) => flat.push({ line, column, ch }));
    flat.push({ line, column: Array.from(text).length, ch: "\n" });
  });
  let index = flat.findIndex(
    (entry) =>
      entry.line === state.cursor.line && entry.column === state.cursor.column,
  );
  if (index === -1) index = flat.length - 1;
  const isWord = (ch) => /[\p{L}\p{N}_]/u.test(ch);
  if (direction > 0) {
    while (index < flat.length - 1 && isWord(flat[index].ch)) index += 1;
    while (index < flat.length - 1 && !isWord(flat[index].ch)) index += 1;
  } else {
    index = Math.max(0, index - 1);
    while (index > 0 && !isWord(flat[index].ch)) index -= 1;
    while (index > 0 && isWord(flat[index - 1].ch)) index -= 1;
  }
  const target = flat[index] || { line: 0, column: 0 };
  moveCursor(target.line, target.column, state.selecting);
  await refresh();
}

/* Normal mode: selection-first modal editing. Space opens the key
 * menu, so bindings are discoverable in place, not memorized. */
async function handleNormalKey(event) {
  const mod = event.ctrlKey || event.metaKey;
  const key = event.key;
  const { line, column } = state.cursor;
  const extend = state.selecting;
  if (state.spacePending) {
    state.spacePending = false;
    $("key-menu").hidden = true;
    if (key === "f") {
      showPanel("search");
      $("query").focus();
      $("query").select();
    } else if (key === "o") {
      setRightOpen(!state.rightOpen);
    } else if (key === "s") {
      await saveDocument();
    } else if (key === "e") {
      showPanel("project");
    } else if (key === "l") {
      showPanel("journal");
    }
    return true;
  }
  if (mod && key.toLowerCase() === "r") {
    state.anchor = null;
    await applyStats(await backend.redo());
    return true;
  }
  if (mod) return false; // shared Ctrl bindings fall through
  switch (key) {
    case "Escape":
      state.selecting = false;
      state.anchor = null;
      $("key-menu").hidden = true;
      await refresh();
      return true;
    case "i":
      setMode("insert");
      return true;
    case "a":
      moveCursor(line, column + 1, false);
      setMode("insert");
      await refresh();
      return true;
    case "h":
    case "ArrowLeft":
      moveCursor(line, Math.max(0, column - 1), extend);
      break;
    case "l":
    case "ArrowRight":
      moveCursor(line, column + 1, extend);
      break;
    case "j":
    case "ArrowDown":
      moveCursor(Math.min(state.stats.lines - 1, line + 1), column, extend);
      break;
    case "k":
    case "ArrowUp":
      moveCursor(Math.max(0, line - 1), column, extend);
      break;
    case "w":
      await wordMove(1);
      return true;
    case "b":
      await wordMove(-1);
      return true;
    case "g":
      if (state.pendingG) {
        state.pendingG = false;
        moveCursor(0, 0, extend);
      } else {
        state.pendingG = true;
        return true;
      }
      break;
    case "G":
      moveCursor(state.stats.lines - 1, 0, extend);
      break;
    case "0":
      moveCursor(line, 0, extend);
      break;
    case "$": {
      const current = state.lines[line - state.topLine] || "";
      moveCursor(line, Array.from(current).length, extend);
      break;
    }
    case "v":
      state.selecting = !state.selecting;
      state.anchor = state.selecting ? { ...state.cursor } : null;
      break;
    case "x":
      await deleteChar();
      return true;
    case "u":
      state.anchor = null;
      state.selecting = false;
      await applyStats(await backend.undo());
      return true;
    case " ":
      state.spacePending = true;
      $("key-menu").hidden = false;
      return true;
    default:
      return true; // unbound keys never insert text in Normal mode
  }
  state.pendingG = false;
  await refresh();
  return true;
}

async function handleKey(event) {
  const mod = event.ctrlKey || event.metaKey;
  const key = event.key;
  const { line, column } = state.cursor;
  try {
    if (key === "Escape" && state.mode === "insert") {
      event.preventDefault();
      setMode("normal");
      return;
    }
    if (state.mode === "normal" && (await handleNormalKey(event))) {
      event.preventDefault();
      return;
    }
    if (mod && key.toLowerCase() === "s") {
      event.preventDefault();
      await saveDocument();
    } else if (mod && key.toLowerCase() === "z") {
      event.preventDefault();
      state.anchor = null;
      await applyStats(await (event.shiftKey ? backend.redo() : backend.undo()));
    } else if (mod && key.toLowerCase() === "y") {
      event.preventDefault();
      state.anchor = null;
      await applyStats(await backend.redo());
    } else if (mod && key.toLowerCase() === "f") {
      event.preventDefault();
      showPanel("search");
      $("query").focus();
      $("query").select();
    } else if (mod && key.toLowerCase() === "a") {
      event.preventDefault();
      const last = await backend.getLines(state.stats.lines - 1, 1);
      state.anchor = { line: 0, column: 0 };
      state.cursor = {
        line: state.stats.lines - 1,
        column: Array.from(last[0] || "").length,
      };
      await refresh();
    } else if (mod && key.toLowerCase() === "c") {
      const text = await selectedText();
      if (text && navigator.clipboard) await navigator.clipboard.writeText(text);
    } else if (mod && key.toLowerCase() === "x") {
      event.preventDefault();
      const text = await selectedText();
      if (text && navigator.clipboard) await navigator.clipboard.writeText(text);
      if (text) await backspace();
    } else if (mod && key.toLowerCase() === "v") {
      event.preventDefault();
      if (navigator.clipboard && navigator.clipboard.readText) {
        const text = await navigator.clipboard.readText();
        if (text) await insertText(text.replace(/\r\n/g, "\n"));
      }
    } else if (key === "Enter") {
      event.preventDefault();
      await insertText("\n");
    } else if (key === "Backspace") {
      event.preventDefault();
      await backspace();
    } else if (key === "Delete") {
      event.preventDefault();
      await deleteChar();
    } else if (key === "ArrowLeft") {
      event.preventDefault();
      moveCursor(line, Math.max(0, column - 1), event.shiftKey);
      await refresh();
    } else if (key === "ArrowRight") {
      event.preventDefault();
      moveCursor(line, column + 1, event.shiftKey);
      await refresh();
    } else if (key === "ArrowUp") {
      event.preventDefault();
      moveCursor(Math.max(0, line - 1), column, event.shiftKey);
      await refresh();
    } else if (key === "ArrowDown") {
      event.preventDefault();
      moveCursor(Math.min(state.stats.lines - 1, line + 1), column, event.shiftKey);
      await refresh();
    } else if (key === "Home") {
      event.preventDefault();
      moveCursor(line, 0, event.shiftKey);
      await refresh();
    } else if (key === "End") {
      event.preventDefault();
      const current = state.lines[line - state.topLine] || "";
      moveCursor(line, Array.from(current).length, event.shiftKey);
      await refresh();
    } else if (key === "PageDown") {
      event.preventDefault();
      moveCursor(
        Math.min(state.stats.lines - 1, line + visibleCount()),
        column,
        event.shiftKey,
      );
      await refresh();
    } else if (key === "PageUp") {
      event.preventDefault();
      moveCursor(Math.max(0, line - visibleCount()), column, event.shiftKey);
      await refresh();
    } else if (key === "Tab") {
      event.preventDefault();
      await insertText("    ");
    } else if (key.length === 1 && !mod && !event.altKey) {
      event.preventDefault();
      await insertText(key);
    }
  } catch (error) {
    log(String(error), "error");
    $("status-message").textContent = String(error);
  }
}

function positionFromEvent(event) {
  const rect = editor.getBoundingClientRect();
  const line =
    state.topLine + Math.floor((event.clientY - rect.top - 6) / LINE_HEIGHT);
  const clampedLine = Math.max(0, Math.min(state.stats.lines - 1, line));
  const text = state.lines[clampedLine - state.topLine] || "";
  const canvas = positionFromEvent.canvas ||
    (positionFromEvent.canvas = document.createElement("canvas").getContext("2d"));
  canvas.font = "13px 'JetBrains Mono', ui-monospace, monospace";
  const charWidth = canvas.measureText("M").width || 7.8;
  const column = Math.round((event.clientX - rect.left - 70) / charWidth);
  return {
    line: clampedLine,
    column: Math.max(0, Math.min(Array.from(text).length, column)),
  };
}

let dragging = false;
editor.addEventListener("mousedown", async (event) => {
  if (!state.stats) return;
  dragging = true;
  state.cursor = positionFromEvent(event);
  state.anchor = { ...state.cursor };
  editor.focus();
  await refresh();
});
editor.addEventListener("mousemove", async (event) => {
  if (!dragging || !state.stats) return;
  state.cursor = positionFromEvent(event);
  await refresh();
});
window.addEventListener("mouseup", () => {
  dragging = false;
  if (state.anchor && !selectionRange()) state.anchor = null;
});

editor.addEventListener(
  "wheel",
  async (event) => {
    if (!state.stats) return;
    event.preventDefault();
    const delta = Math.sign(event.deltaY) * 3;
    state.topLine = Math.max(
      0,
      Math.min(state.stats.lines - 1, state.topLine + delta),
    );
    state.lines = await backend.getLines(state.topLine, visibleCount());
    renderLines();
  },
  { passive: false },
);

/* Scrollbar drag / click */
let scrollbarDrag = false;
async function scrollbarJump(event) {
  if (!state.stats) return;
  const track = $("scrollbar").getBoundingClientRect();
  const ratio = Math.max(0, Math.min(1, (event.clientY - track.top) / track.height));
  state.topLine = Math.floor(ratio * Math.max(0, state.stats.lines - visibleCount()));
  state.lines = await backend.getLines(state.topLine, visibleCount());
  renderLines();
}
$("scrollbar").addEventListener("mousedown", async (event) => {
  scrollbarDrag = true;
  await scrollbarJump(event);
});
window.addEventListener("mousemove", async (event) => {
  if (scrollbarDrag) await scrollbarJump(event);
});
window.addEventListener("mouseup", () => {
  scrollbarDrag = false;
});

/* ------------------------------------------------------------------ */
/* Documents                                                           */
/* ------------------------------------------------------------------ */

async function openPath(path) {
  state.cursor = { line: 0, column: 0 };
  state.anchor = null;
  state.topLine = 0;
  state.changedLines.clear();
  state.matches = [];
  state.matchQuery = "";
  const stats = await backend.open(path);
  await applyStats(stats, { outline: true });
  log(`Opened ${stats.path} (${stats.lines.toLocaleString()} lines, ${stats.bytes.toLocaleString()} bytes)`);
  if (stats.recovered_transactions > 0) {
    log(
      `Recovered ${stats.recovered_transactions} journaled transaction(s)` +
        (stats.torn_tail ? "; torn tail ignored" : ""),
      "warn",
    );
  }
  editor.focus();
}

async function activateTab(name) {
  if (backend.kind !== "memory") return;
  if (state.stats && fileName(state.stats.path) === name) return;
  state.cursor = { line: 0, column: 0 };
  state.anchor = null;
  state.topLine = 0;
  state.changedLines.clear();
  state.matches = [];
  state.matchQuery = "";
  await applyStats(backend.activate(name), { outline: true });
  editor.focus();
}

async function closeDocument(name) {
  if (backend.kind === "memory") {
    const index = backend.docs.findIndex((doc) => doc.name === name);
    if (index === -1) return;
    const wasActive = state.stats && fileName(state.stats.path) === name;
    backend.docs.splice(index, 1);
    if (!backend.docs.length) {
      state.stats = null;
      await refresh();
      return;
    }
    if (wasActive) {
      await activateTab(backend.docs[0].name);
    } else {
      renderChrome();
    }
    return;
  }
  state.stats = null;
  state.lines = [];
  await refresh();
}

async function saveDocument() {
  if (!state.stats) return;
  const stats = await backend.save();
  state.changedLines.clear();
  await applyStats(stats);
  log(
    backend.kind === "tauri"
      ? `Saved ${stats.path}`
      : `Saved ${stats.path} (preview: in-memory only)`,
    "ok",
  );
}

$("open").addEventListener("click", async () => {
  const path = $("path").value.trim();
  if (!path) return;
  try {
    await openPath(path);
  } catch (error) {
    log(String(error), "error");
  }
});
$("path").addEventListener("keydown", (event) => {
  if (event.key === "Enter") $("open").click();
});
$("save").addEventListener("click", saveDocument);
$("undo").addEventListener("click", async () => {
  state.anchor = null;
  await applyStats(await backend.undo());
});
$("redo").addEventListener("click", async () => {
  state.anchor = null;
  await applyStats(await backend.redo());
});

/* ------------------------------------------------------------------ */
/* Find                                                                */
/* ------------------------------------------------------------------ */

async function runFind() {
  const query = $("query").value;
  const summary = $("find-summary");
  const list = $("find-results");
  list.textContent = "";
  state.matches = [];
  state.matchQuery = query;
  if (!state.stats || !query) {
    summary.textContent = "Type and press Enter.";
    renderLines();
    return;
  }
  state.matches = await backend.find(query);
  summary.textContent =
    state.matches.length >= FIND_LIMIT
      ? `${FIND_LIMIT}+ matches (truncated)`
      : `${state.matches.length} match${state.matches.length === 1 ? "" : "es"}`;
  const previews = new Map();
  for (const match of state.matches.slice(0, 200)) {
    if (!previews.has(match.line)) {
      const lines = await backend.getLines(match.line, 1);
      previews.set(match.line, lines[0] || "");
    }
    const row = document.createElement("div");
    row.className = "result-row";
    const where = document.createElement("span");
    where.className = "where";
    where.textContent = `${match.line + 1}:${match.column + 1}`;
    const preview = document.createElement("span");
    preview.className = "preview";
    const text = previews.get(match.line);
    const chars = Array.from(text);
    const queryLength = Array.from(query).length;
    preview.append(
      document.createTextNode(chars.slice(0, match.column).join("")),
    );
    const mark = document.createElement("mark");
    mark.textContent = chars
      .slice(match.column, match.column + queryLength)
      .join("");
    preview.append(
      mark,
      document.createTextNode(chars.slice(match.column + queryLength).join("")),
    );
    row.append(where, preview);
    row.addEventListener("click", async () => {
      state.cursor = { line: match.line, column: match.column };
      state.anchor = null;
      await refresh(true);
      editor.focus();
    });
    list.append(row);
  }
  renderLines();
}
$("query").addEventListener("keydown", (event) => {
  if (event.key === "Enter") runFind();
  if (event.key === "Escape") editor.focus();
});

/* ------------------------------------------------------------------ */
/* Panels: cards summoned from the rail, never permanent chrome       */
/* ------------------------------------------------------------------ */

const PANEL_TITLES = { project: "Files", search: "Find", journal: "Layers" };

function showPanel(name) {
  state.panel = name;
  state.leftOpen = true;
  $("left-panel").hidden = false;
  $("left-resizer").hidden = false;
  $("panel-title").textContent = PANEL_TITLES[name];
  for (const key of Object.keys(PANEL_TITLES)) {
    $(`panel-${key}`).hidden = key !== name;
  }
  document.querySelectorAll("#rail .rail-btn[data-panel]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.panel === name);
  });
  refresh();
}
function hideLeftPanel() {
  state.leftOpen = false;
  $("left-panel").hidden = true;
  $("left-resizer").hidden = true;
  document.querySelectorAll("#rail .rail-btn[data-panel]").forEach((btn) => {
    btn.classList.remove("active");
  });
  refresh();
}
document.querySelectorAll("#rail .rail-btn[data-panel]").forEach((btn) => {
  btn.addEventListener("click", () => {
    if (state.leftOpen && state.panel === btn.dataset.panel) hideLeftPanel();
    else showPanel(btn.dataset.panel);
  });
});
$("panel-close").addEventListener("click", hideLeftPanel);
$("keys-toggle").addEventListener("click", () => {
  $("key-menu").hidden = !$("key-menu").hidden;
});
$("focus-toggle").addEventListener("click", () => {
  document.body.classList.toggle("focus");
  refresh();
  editor.focus();
});

function setBottomOpen(open) {
  state.bottomOpen = open;
  $("bottom-panel").hidden = !open;
  $("bottom-resizer").hidden = !open;
  $("bottom-toggle").classList.toggle("active", open);
  refresh();
}
$("bottom-toggle").addEventListener("click", () => setBottomOpen(!state.bottomOpen));
$("bottom-close").addEventListener("click", () => setBottomOpen(false));
document.querySelectorAll(".bottom-tab").forEach((tab) => {
  tab.addEventListener("click", () => {
    document.querySelectorAll(".bottom-tab").forEach((entry) =>
      entry.classList.toggle("active", entry === tab),
    );
    $("output-log").hidden = tab.dataset.bottom !== "output";
    $("problems").hidden = tab.dataset.bottom !== "problems";
  });
});

function setRightOpen(open) {
  state.rightOpen = open;
  $("right-panel").hidden = !open;
  $("right-resizer").hidden = !open;
  $("structure-toggle").classList.toggle("active", open);
  refresh();
}
$("structure-toggle").addEventListener("click", () => setRightOpen(!state.rightOpen));
$("right-close").addEventListener("click", () => setRightOpen(false));

/* Panel resizing */
function dragResize(handle, onMove) {
  handle.addEventListener("mousedown", (event) => {
    event.preventDefault();
    const move = (moveEvent) => onMove(moveEvent);
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      refresh();
    };
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  });
}
dragResize($("left-resizer"), (event) => {
  const width = Math.max(180, Math.min(520, event.clientX - 76));
  document.documentElement.style.setProperty("--left-width", `${width}px`);
});
dragResize($("right-resizer"), (event) => {
  const width = Math.max(
    180,
    Math.min(520, window.innerWidth - 18 - event.clientX),
  );
  document.documentElement.style.setProperty("--right-width", `${width}px`);
});
dragResize($("bottom-resizer"), (event) => {
  const height = Math.max(
    80,
    Math.min(480, window.innerHeight - 36 - event.clientY),
  );
  document.documentElement.style.setProperty("--bottom-height", `${height}px`);
});

window.addEventListener("resize", () => refresh());

/* ------------------------------------------------------------------ */
/* Command palette: every action, file, and heading in one place      */
/* ------------------------------------------------------------------ */

let paletteItems = [];
let paletteIndex = 0;

function paletteActions() {
  const actions = [
    { kind: "command", label: "Open file by path", hint: "Files panel", run: () => { showPanel("project"); $("path").focus(); } },
    { kind: "command", label: "Save", hint: "Ctrl+S", run: () => saveDocument() },
    { kind: "command", label: "Undo", hint: "Ctrl+Z", run: async () => { state.anchor = null; await applyStats(await backend.undo()); } },
    { kind: "command", label: "Redo", hint: "Ctrl+Shift+Z", run: async () => { state.anchor = null; await applyStats(await backend.redo()); } },
    { kind: "command", label: "Find in file", hint: "Ctrl+F", run: () => { showPanel("search"); $("query").focus(); $("query").select(); } },
    { kind: "command", label: "Toggle Files panel", hint: "", run: () => (state.leftOpen && state.panel === "project" ? hideLeftPanel() : showPanel("project")) },
    { kind: "command", label: "Toggle Layers panel", hint: "journal", run: () => (state.leftOpen && state.panel === "journal" ? hideLeftPanel() : showPanel("journal")) },
    { kind: "command", label: "Toggle Outline", hint: "", run: () => setRightOpen(!state.rightOpen) },
    { kind: "command", label: "Toggle Output", hint: "", run: () => setBottomOpen(!state.bottomOpen) },
    { kind: "command", label: "Toggle Focus mode", hint: "Ctrl+Shift+F", run: () => { document.body.classList.toggle("focus"); refresh(); } },
    { kind: "command", label: state.mode === "insert" ? "Enter Normal mode" : "Enter Insert mode", hint: "Esc / i", run: () => setMode(state.mode === "insert" ? "normal" : "insert") },
    { kind: "command", label: "Show key menu", hint: "Space", run: () => { $("key-menu").hidden = false; } },
    { kind: "command", label: "Go to top", hint: "gg", run: async () => { moveCursor(0, 0, false); await refresh(true); } },
    { kind: "command", label: "Go to bottom", hint: "G", run: async () => { if (state.stats) { moveCursor(state.stats.lines - 1, 0, false); await refresh(true); } } },
  ];
  if (backend.kind === "memory") {
    for (const doc of backend.docs) {
      actions.push({
        kind: "file",
        label: doc.name,
        hint: doc.path,
        run: () => activateTab(doc.name),
      });
    }
  }
  for (const entry of state.outline) {
    actions.push({
      kind: "heading",
      label: entry.label,
      hint: `line ${entry.line + 1}`,
      run: async () => {
        state.cursor = { line: entry.line, column: 0 };
        state.anchor = null;
        await refresh(true);
      },
    });
  }
  return actions;
}

function fuzzyScore(query, label) {
  const q = query.toLowerCase();
  const text = label.toLowerCase();
  if (!q) return 0;
  const direct = text.indexOf(q);
  if (direct !== -1) return 100 - direct;
  let score = 0;
  let at = 0;
  for (const ch of q) {
    const found = text.indexOf(ch, at);
    if (found === -1) return -1;
    score += found === at ? 3 : 1;
    at = found + 1;
  }
  return score;
}

function renderPalette() {
  const query = $("palette-input").value.trim();
  paletteItems = paletteActions()
    .map((item) => ({ item, score: fuzzyScore(query, item.label) }))
    .filter((entry) => entry.score >= 0)
    .sort((a, b) => b.score - a.score)
    .map((entry) => entry.item);
  paletteIndex = Math.max(0, Math.min(paletteIndex, paletteItems.length - 1));
  const list = $("palette-list");
  list.textContent = "";
  if (!paletteItems.length) {
    const empty = document.createElement("div");
    empty.className = "palette-empty";
    empty.textContent = "No matching command, file, or heading.";
    list.append(empty);
    return;
  }
  paletteItems.forEach((item, index) => {
    const row = document.createElement("div");
    row.className = "palette-row" + (index === paletteIndex ? " selected" : "");
    const kind = document.createElement("span");
    kind.className = "kind";
    kind.textContent = item.kind;
    const label = document.createElement("span");
    label.className = "label";
    label.textContent = item.label;
    const hint = document.createElement("span");
    hint.className = "hint";
    hint.textContent = item.hint;
    row.append(kind, label, hint);
    row.addEventListener("click", () => runPaletteItem(index));
    list.append(row);
  });
  const selected = list.children[paletteIndex];
  if (selected) selected.scrollIntoView({ block: "nearest" });
}

async function runPaletteItem(index) {
  const item = paletteItems[index];
  closePalette();
  if (item) await item.run();
  editor.focus();
}
function openPalette() {
  $("palette").hidden = false;
  $("palette-input").value = "";
  paletteIndex = 0;
  renderPalette();
  $("palette-input").focus();
}
function closePalette() {
  $("palette").hidden = true;
}
$("palette-open").addEventListener("click", openPalette);
$("palette").addEventListener("mousedown", (event) => {
  if (event.target === $("palette")) closePalette();
});
$("palette-input").addEventListener("input", () => {
  paletteIndex = 0;
  renderPalette();
});
$("palette-input").addEventListener("keydown", (event) => {
  if (event.key === "ArrowDown") {
    event.preventDefault();
    paletteIndex = Math.min(paletteItems.length - 1, paletteIndex + 1);
    renderPalette();
  } else if (event.key === "ArrowUp") {
    event.preventDefault();
    paletteIndex = Math.max(0, paletteIndex - 1);
    renderPalette();
  } else if (event.key === "Enter") {
    event.preventDefault();
    runPaletteItem(paletteIndex);
  } else if (event.key === "Escape") {
    event.preventDefault();
    closePalette();
    editor.focus();
  }
});

/* Global shortcuts that work from any surface. */
window.addEventListener(
  "keydown",
  (event) => {
    const mod = event.ctrlKey || event.metaKey;
    if (mod && (event.key.toLowerCase() === "k" ||
        (event.shiftKey && event.key.toLowerCase() === "p"))) {
      event.preventDefault();
      if ($("palette").hidden) openPalette();
      else closePalette();
    } else if (mod && event.shiftKey && event.key.toLowerCase() === "f") {
      event.preventDefault();
      document.body.classList.toggle("focus");
      refresh();
    }
  },
  { capture: true },
);

/* ------------------------------------------------------------------ */
/* Boot                                                                */
/* ------------------------------------------------------------------ */

(async () => {
  setBottomOpen(false);
  if (backend.kind === "memory") {
    await applyStats(backend.activate(backend.docs[0].name), { outline: true });
    log("Web preview: in-memory document. The desktop build uses the Rust core with a durable journal.");
    log("Opened palim/welcome.md");
  } else {
    await refresh();
    log("Palim ready. Open a file by path.");
  }
  editor.focus();
})();
