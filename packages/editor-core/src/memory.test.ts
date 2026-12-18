/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it, vi } from "vitest";
import { createMemoryBackend } from "./memory";
import { tokenize } from "./tokenize";
import type { SeedDoc } from "./types";

const seed = (text: string): SeedDoc[] => [
  { name: "note.md", path: "palim/note.md", text },
];

/** Id of the first seeded document. */
const firstId = (backend: ReturnType<typeof createMemoryBackend>): number =>
  backend.docs[0]?.id ?? 0;

describe("memory backend", () => {
  it("starts empty, with no seeded documents or workspace", async () => {
    const backend = createMemoryBackend();
    expect(backend.kind).toBe("memory");
    expect(backend.docs).toEqual([]);
    expect(await backend.workspace()).toBeNull();
    await expect(backend.open("palim/welcome.md")).rejects.toThrow(
      "could not be opened",
    );
  });

  it("reports real stats for a seeded document", async () => {
    const backend = createMemoryBackend(seed("xin chào 🎉\nsecond"));
    const stats = await backend.open("palim/note.md");
    expect(stats.path).toBe("palim/note.md");
    expect(stats.dirty).toBe(false);
    expect(stats.undo_depth).toBe(0);
    expect(stats.encoding).toBe("UTF-8");
    expect(stats.line_ending).toBe("LF");
    expect(stats.lines).toBe(2);
    /* Bytes are UTF-8 bytes, not UTF-16 code units. */
    expect(stats.bytes).toBe(
      new TextEncoder().encode("xin chào 🎉\nsecond").length,
    );
  });

  it("counts lines like the Rust core: trailing newline adds one", async () => {
    const trailing = createMemoryBackend(seed("a\nb\n"));
    expect((await trailing.open("palim/note.md")).lines).toBe(3);
    expect(await trailing.getLines(firstId(trailing), 0, 3)).toEqual(["a", "b", ""]);
    const empty = createMemoryBackend(seed(""));
    expect((await empty.open("palim/note.md")).lines).toBe(1);
    expect(await empty.getLines(firstId(empty), 0, 1)).toEqual([""]);
  });

  it("inserts within a line and across lines", async () => {
    const backend = createMemoryBackend(seed("hello world"));
    let stats = await backend.insert(firstId(backend), 0, 5, ",");
    expect(stats.dirty).toBe(true);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["hello, world"]);
    stats = await backend.insert(firstId(backend), 0, 6, "\nbrave new");
    expect(stats.lines).toBe(2);
    expect(await backend.getLines(firstId(backend), 0, 2)).toEqual(["hello,", "brave new world"]);
  });

  it("deletes a range spanning lines", async () => {
    const backend = createMemoryBackend(seed("one\ntwo\nthree"));
    await backend.deleteRange(firstId(backend), 0, 1, 2, 2);
    expect(await backend.getLines(firstId(backend), 0, 5)).toEqual(["oree"]);
  });

  it("undoes and redoes edits", async () => {
    const backend = createMemoryBackend(seed("abc"));
    await backend.insert(firstId(backend), 0, 3, "d");
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abcd"]);
    let stats = await backend.undo(firstId(backend));
    expect(stats.redo_depth).toBe(1);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abc"]);
    stats = await backend.redo(firstId(backend));
    expect(stats.undo_depth).toBe(1);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abcd"]);
    /* A fresh edit clears the redo stack. */
    await backend.undo(firstId(backend));
    await backend.insert(firstId(backend), 0, 0, "z");
    stats = await backend.redo(firstId(backend));
    expect(stats.redo_depth).toBe(0);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["zabc"]);
  });

  it("saves by clearing the dirty flag", async () => {
    const backend = createMemoryBackend(seed("abc"));
    await backend.insert(firstId(backend), 0, 0, "z");
    const stats = await backend.save(firstId(backend));
    expect(stats.dirty).toBe(false);
  });

  it("finds matches with line, column, and offset", async () => {
    const backend = createMemoryBackend(seed("foo bar foo\nbaz foo"));
    expect(await backend.find(firstId(backend), "foo")).toEqual({
      matches: [
        { line: 0, column: 0, offset: 0 },
        { line: 0, column: 8, offset: 8 },
        { line: 1, column: 4, offset: 16 },
      ],
      total: 3,
    });
    expect(await backend.find(firstId(backend), "")).toEqual({
      matches: [],
      total: 0,
    });
  });

  it("counts columns in code points, not UTF-16 units", async () => {
    const backend = createMemoryBackend(seed("a\u{1F600}b foo"));
    const { matches } = await backend.find(firstId(backend), "foo");
    expect(matches[0]?.column).toBe(4);
    /* Offset is a document byte offset, as the Rust core reports. */
    expect(matches[0]?.offset).toBe(7);
  });

  it("filters lines by substring and reports rows", async () => {
    const backend = createMemoryBackend([
      { name: "app.log", path: "preview/app.log", text: "INFO a\nERROR b\nINFO c\nERROR d" },
    ]);
    const stats = await backend.activate(1);
    expect(await backend.setFilter(stats.id, "ERROR")).toEqual({ total: 2 });
    expect(await backend.getFilteredLines(stats.id, 0, 10)).toEqual([
      { line: 1, text: "ERROR b" },
      { line: 3, text: "ERROR d" },
    ]);
    expect(await backend.rowOfLine(stats.id, 3)).toBe(1);
    expect(await backend.rowOfLine(stats.id, 2)).toBeNull();
    const poll = await backend.pollTail(stats.id);
    expect(poll.outcome).toBe("changed");
    expect(poll.filterTotal).toBe(2);
    await backend.setFilter(stats.id, null);
    expect(await backend.rowOfLine(stats.id, 2)).toBe(2);
  });

  it("replaces all occurrences as one undo step", async () => {
    const backend = createMemoryBackend(seed("foo foo\nfoo"));
    const result = await backend.replaceAll(firstId(backend), "foo", "bar");
    expect(result.replaced).toBe(3);
    expect(result.stats.dirty).toBe(true);
    expect(await backend.getLines(firstId(backend), 0, 2)).toEqual(["bar bar", "bar"]);
    await backend.undo(firstId(backend));
    expect(await backend.getLines(firstId(backend), 0, 2)).toEqual(["foo foo", "foo"]);
    const none = await backend.replaceAll(firstId(backend), "missing", "x");
    expect(none.replaced).toBe(0);
    expect((await backend.replaceAll(firstId(backend), "", "x")).replaced).toBe(0);
  });

  it("tracks encoding and line ending changes", async () => {
    const backend = createMemoryBackend(seed("abc"));
    let stats = await backend.setEncoding(firstId(backend), "Windows-1258", "convert");
    expect(stats.encoding).toBe("Windows-1258");
    expect(stats.dirty).toBe(true);
    await backend.save(firstId(backend));
    await backend.insert(firstId(backend), 0, 3, "d");
    stats = await backend.setEncoding(firstId(backend), "UTF-8", "reopen");
    expect(stats.encoding).toBe("UTF-8");
    expect(stats.dirty).toBe(false);
    /* Reopen reinterprets the saved bytes and discards edits. */
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abc"]);
    stats = await backend.setLineEnding(firstId(backend), "CRLF");
    expect(stats.line_ending).toBe("CRLF");
    expect(stats.dirty).toBe(true);
  });

  it("loads settings as missing until they are created", async () => {
    const backend = createMemoryBackend();
    const files = await backend.loadSettings();
    expect(files.user.path).toBe("~/.palim/settings.json");
expect(files.workspace.path).toBe(".palim/settings.json");
    expect(files.user.exists).toBe(false);
    expect(files.user.text).toBe("");
    expect(files.workspace.exists).toBe(false);
    const ensured = await backend.ensureSettings("user");
    expect(ensured.exists).toBe(true);
    expect(ensured.text).toContain('"keyBindings"');
  });

  it("writes settings and opens them as scoped documents", async () => {
    const backend = createMemoryBackend();
    const written = await backend.writeSettings(
      "workspace",
      '{ "keyBindings": [{ "command": "save", "keys": "ctrl+w" }] }',
    );
    expect(written.exists).toBe(true);
    const opened = await backend.open(written.path);
    expect(opened.path).toBe(".palim/settings.json");
    expect(backend.docs.map((doc) => doc.name)).toContain(
      "settings.json (Workspace)",
    );
    expect((await backend.getLines(opened.id, 0, 1))[0]).toContain("ctrl+w");

    /* Editing then saving the settings document persists it. */
    await backend.insert(opened.id, 0, 0, "// edited\n");
    await backend.save(opened.id);
    const reloaded = await backend.loadSettings();
    expect(reloaded.workspace.text).toContain("// edited");
  });

  it("keeps documents independent across activate and open", async () => {
    const backend = createMemoryBackend([
      { name: "a.md", path: "notes/a.md", text: "a" },
      { name: "b.sql", path: "notes/b.sql", text: "select 1" },
    ]);
    await backend.insert(firstId(backend), 0, 0, "edited ");
    const sql = await backend.activate(backend.docs[1]?.id ?? 0);
    expect(sql.path).toBe("notes/b.sql");
    expect(sql.dirty).toBe(false);
    const first = await backend.activate(firstId(backend));
    expect(first.dirty).toBe(true);
  });
  it("opens the same path once and activates the existing tab", async () => {
    const backend = createMemoryBackend(seed("note"));
    const again = await backend.open("palim/note.md");
    expect(again.id).toBe(firstId(backend));
    expect(backend.docs).toHaveLength(1);
  });

  it("creates untitled documents and saves them under a path", async () => {
    const backend = createMemoryBackend();
    const untitled = await backend.newDocument();
    expect(untitled.name).toBe("Untitled-1");
    expect(untitled.path).toBeNull();
    expect(untitled.dirty).toBe(false);
    await backend.insert(untitled.id, 0, 0, "draft");
    await expect(backend.save(untitled.id)).rejects.toThrow("untitled");
    const saved = await backend.saveAs(untitled.id, "notes/draft.md");
    expect(saved.name).toBe("draft.md");
    expect(saved.path).toBe("notes/draft.md");
    expect(saved.dirty).toBe(false);
    const second = await backend.newDocument();
    expect(second.name).toBe("Untitled-2");
    await expect(
      backend.saveAs(second.id, "notes/draft.md"),
    ).rejects.toThrow("already open");
  });

  it("lists a newly saved file in its directory tree", async () => {
    const backend = createMemoryBackend();
    const untitled = await backend.newDocument();
    await backend.insert(untitled.id, 0, 0, "draft");
    await backend.saveAs(untitled.id, "notes/draft.md");
    const listing = await backend.listDirectory("notes");
    expect(listing.entries.map((entry) => entry.name)).toEqual([
      "draft.md",
    ]);
    await backend.close(untitled.id, false);
    const reopened = await backend.open("notes/draft.md");
    expect(await backend.getLines(reopened.id, 0, 1)).toEqual(["draft"]);
  });

  it("closes documents by id and lists the rest in tab order", async () => {
    const backend = createMemoryBackend(seed("note"));
    const untitled = await backend.newDocument();
    const remaining = await backend.close(firstId(backend), true);
    expect(remaining.map((doc) => doc.name)).toEqual(["Untitled-1"]);
    await expect(backend.activate(999)).rejects.toThrow("not open");
    expect((await backend.listDocuments()).map((doc) => doc.id)).toContain(
      untitled.id,
    );
  });
});

describe("memory backend directory picker", () => {
  it("keeps a directory selection that arrives after focus returns", async () => {
    vi.useFakeTimers();
    const listeners = new Map<string, () => void>();
    const input = {
      type: "",
      style: {} as Record<string, string>,
      files: null as File[] | null,
      onchange: null as (() => void) | null,
      oncancel: null as (() => void) | null,
      setAttribute: vi.fn(),
      remove: vi.fn(),
      click: vi.fn(),
    };
    vi.stubGlobal("window", {
      addEventListener: (name: string, listener: () => void) => {
        listeners.set(name, listener);
      },
      removeEventListener: (name: string) => {
        listeners.delete(name);
      },
      setTimeout,
      clearTimeout,
      localStorage: { getItem: () => null, setItem: () => undefined },
    });
    vi.stubGlobal("document", {
      createElement: () => input,
      body: { append: () => undefined },
    });
    try {
      const backend = createMemoryBackend();
      const picked = backend.pickOpenDirectory();
      /* The picker dialog closes and focus returns before the
       * browser finishes enumerating the directory and fires
       * change; that order must not read as a cancel. */
      listeners.get("focus")?.();
      await vi.advanceTimersByTimeAsync(1000);
      const file = new File(["hello"], "main.ts");
      Object.defineProperty(file, "webkitRelativePath", {
        value: "proj/src/main.ts",
      });
      input.files = [file];
      input.onchange?.();
      const listing = await picked;
      expect(listing?.path).toBe("proj");
      expect(listing?.entries.map((entry) => entry.name)).toEqual(["src"]);
      expect(await backend.workspace()).toEqual(listing);
    } finally {
      vi.unstubAllGlobals();
      vi.useRealTimers();
    }
  });
});

describe("memory backend empty directory picker", () => {
  it("opens an empty folder without inventing a name", async () => {
    const input = {
      type: "",
      style: {} as Record<string, string>,
      files: [] as File[],
      onchange: null as (() => void) | null,
      oncancel: null as (() => void) | null,
      setAttribute: vi.fn(),
      remove: vi.fn(),
      click: vi.fn(),
    };
    vi.stubGlobal("window", {
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      setTimeout,
      clearTimeout,
      localStorage: { getItem: () => null, setItem: () => undefined },
    });
    vi.stubGlobal("document", {
      createElement: () => input,
      body: { append: () => undefined },
    });
    try {
      const backend = createMemoryBackend();
      const picked = backend.pickOpenDirectory();
      input.onchange?.();
      const listing = await picked;
      /* The picker reported no name, so none is invented:
       * the root path and name are empty and entry paths are
       * relative to the folder. */
      expect(listing?.path).toBe("");
      expect(listing?.name).toBe("");
      expect(listing?.entries).toEqual([]);
      expect(await backend.workspace()).toEqual(listing);
      /* New entries can be created in the empty folder. */
      const created = await backend.createEntry(
        listing?.path ?? "",
        "note.md",
        false,
      );
      expect(created).toBe("note.md");
      const folder = await backend.createEntry("", "docs", true);
      expect(folder).toBe("docs");
      expect(await backend.createEntry(folder, "guide.md", false)).toBe(
        "docs/guide.md",
      );
      const reopened = await backend.listDirectory("");
      expect(reopened.name).toBe("");
      expect(reopened.entries.map((entry) => entry.path)).toEqual([
        "docs",
        "note.md",
      ]);
      /* Folder search runs against the unnamed root too. */
      const stats = await backend.open(created);
      await backend.insert(stats.id, 0, 0, "needle");
      const found = await backend.searchFolder("", "needle", {
        caseSensitive: false,
        wholeWord: false,
      });
      expect(found.total).toBe(1);
      expect(found.matches[0]?.relativePath).toBe("note.md");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("shows the real name of an empty folder from selection entries", async () => {
    const emptyReader = {
      readEntries: (resolve: (entries: unknown[]) => void) => resolve([]),
    };
    const input = {
      type: "",
      style: {} as Record<string, string>,
      files: [] as File[],
      webkitEntries: [
        {
          isDirectory: true,
          isFile: false,
          name: "myproj",
          createReader: () => emptyReader,
        },
      ],
      onchange: null as (() => void) | null,
      oncancel: null as (() => void) | null,
      setAttribute: vi.fn(),
      remove: vi.fn(),
      click: vi.fn(),
    };
    vi.stubGlobal("window", {
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      setTimeout,
      clearTimeout,
      localStorage: { getItem: () => null, setItem: () => undefined },
    });
    vi.stubGlobal("document", {
      createElement: () => input,
      body: { append: () => undefined },
    });
    try {
      const backend = createMemoryBackend();
      const picked = backend.pickOpenDirectory();
      input.onchange?.();
      const listing = await picked;
      expect(listing?.path).toBe("myproj");
      expect(listing?.name).toBe("myproj");
      expect(listing?.entries).toEqual([]);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("opens a dropped empty folder as the workspace under its name", async () => {
    const backend = createMemoryBackend();
    const result = await backend.importFiles(null, [], ["myproj"]);
    expect(result.opened).toEqual([]);
    expect(result.workspace?.path).toBe("myproj");
    expect(result.workspace?.name).toBe("myproj");
    expect(result.workspace?.entries).toEqual([]);
    expect(await backend.workspace()).toEqual(result.workspace);
  });

  it("imports a dropped empty folder into a tree folder", async () => {
    const backend = createMemoryBackend();
    await backend.importFiles("proj", [], ["assets"]);
    const listing = await backend.listDirectory("proj");
    expect(listing.entries).toEqual([
      {
        name: "assets",
        path: "proj/assets",
        isDirectory: true,
        isSymlink: false,
      },
    ]);
  });
});

describe("memory backend byte accounting", () => {
  it("tracks UTF-8 bytes across edits, undo, and replace", async () => {
    const backend = createMemoryBackend([
      { name: "a.md", path: "a.md", text: "tiếng\ncat cat" },
    ]);
    const id = firstId(backend);
    const initial = await backend.activate(id);
    expect(initial.bytes).toBe(new TextEncoder().encode("tiếng\ncat cat").length);
    await backend.insert(id, 1, 3, " dog");
    expect((await backend.activate(id)).bytes).toBe(initial.bytes + 4);
    await backend.undo(id);
    expect((await backend.activate(id)).bytes).toBe(initial.bytes);
    const replaced = await backend.replaceAll(id, "cat", "elephant");
    expect(replaced.replaced).toBe(2);
    expect(replaced.stats.bytes).toBe(initial.bytes + 10);
    await backend.undo(id);
    expect((await backend.activate(id)).bytes).toBe(initial.bytes);
    await backend.deleteRange(id, 0, 0, 1, 3);
    expect((await backend.getLines(id, 0, 5))).toEqual([" cat"]);
    await backend.undo(id);
    expect((await backend.getLines(id, 0, 5))).toEqual(["tiếng", "cat cat"]);
  });
});

describe("memory backend invalid positions", () => {
  it("rejects an insert on a line outside the document", async () => {
    const backend = createMemoryBackend(seed("abc\ndef"));
    const id = firstId(backend);
    await expect(backend.insert(id, 99, 0, "x")).rejects.toThrow(
      "line 99 is outside the document",
    );
    const stats = await backend.activate(id);
    expect(stats.lines).toBe(2);
    expect(stats.bytes).toBe(7);
    expect(stats.dirty).toBe(false);
    expect(stats.undo_depth).toBe(0);
    expect(await backend.getLines(id, 0, 5)).toEqual(["abc", "def"]);
  });

  it("clamps an insert column past the line end, undoably", async () => {
    const backend = createMemoryBackend(seed("abc"));
    const id = firstId(backend);
    await backend.insert(id, 0, 99, "d");
    expect(await backend.getLines(id, 0, 1)).toEqual(["abcd"]);
    await backend.undo(id);
    expect(await backend.getLines(id, 0, 1)).toEqual(["abc"]);
    await backend.redo(id);
    expect(await backend.getLines(id, 0, 1)).toEqual(["abcd"]);
  });

  it("rejects NaN, negative, and fractional positions", async () => {
    const backend = createMemoryBackend(seed("abc"));
    const id = firstId(backend);
    await expect(backend.insert(id, Number.NaN, 0, "x")).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.insert(id, 0, -1, "x")).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.insert(id, 0.5, 0, "x")).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.deleteRange(id, 0, 0, Number.NaN, 1)).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.getLines(id, -1, 1)).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.getLines(id, 0, Number.NaN)).rejects.toThrow(
      "non-negative integer",
    );
    expect(await backend.getLines(id, 99, 5)).toEqual([]);
    expect((await backend.activate(id)).dirty).toBe(false);
  });

  it("rejects a delete ending past the last line without corrupting bytes", async () => {
    const backend = createMemoryBackend(seed("abc"));
    const id = firstId(backend);
    await expect(backend.deleteRange(id, 0, 0, 99, 0)).rejects.toThrow(
      "line 99 is outside the document",
    );
    const stats = await backend.activate(id);
    expect(stats.bytes).toBe(3);
    expect(stats.dirty).toBe(false);
    expect(await backend.getLines(id, 0, 1)).toEqual(["abc"]);
  });

  it("clamps delete columns and treats reversed ranges as no-ops", async () => {
    const backend = createMemoryBackend(seed("abc\ndef"));
    const id = firstId(backend);
    const reversed = await backend.deleteRange(id, 1, 2, 0, 1);
    expect(reversed.dirty).toBe(false);
    expect(reversed.undo_depth).toBe(0);
    expect(await backend.getLines(id, 0, 2)).toEqual(["abc", "def"]);
    await backend.deleteRange(id, 0, 1, 0, 99);
    expect(await backend.getLines(id, 0, 2)).toEqual(["a", "def"]);
    await backend.undo(id);
    expect(await backend.getLines(id, 0, 2)).toEqual(["abc", "def"]);
  });

  it("replaces across lines and splits newline replacements", async () => {
    const backend = createMemoryBackend(seed("foo foo\nfoo"));
    const id = firstId(backend);
    const result = await backend.replaceAll(id, "foo", "a\nb");
    expect(result.replaced).toBe(3);
    expect(result.stats.lines).toBe(5);
    expect(await backend.getLines(id, 0, 5)).toEqual([
      "a",
      "b a",
      "b",
      "a",
      "b",
    ]);
    expect(result.stats.bytes).toBe(
      new TextEncoder().encode("a\nb a\nb\na\nb").length,
    );
    await backend.undo(id);
    expect(await backend.getLines(id, 0, 2)).toEqual(["foo foo", "foo"]);
    const spanning = await backend.replaceAll(id, "foo\nfoo", "bar");
    expect(spanning.replaced).toBe(1);
    expect(await backend.getLines(id, 0, 2)).toEqual(["foo bar"]);
  });

  it("closes and reorders when destructured off the backend", async () => {
    const backend = createMemoryBackend(seed("note"));
    const first = await backend.open("palim/note.md");
    const second = await backend.newDocument();
    const { reorderDocuments, close } = backend;
    const listed = await reorderDocuments([second.id, second.id, first.id, 999]);
    expect(listed.map((doc) => doc.id)).toEqual([second.id, first.id]);
    const remaining = await close(second.id, true);
    expect(remaining.map((doc) => doc.id)).toEqual([first.id]);
  });

  it("rejects invalid filter rows", async () => {
    const backend = createMemoryBackend(seed("abc\ndef"));
    const id = firstId(backend);
    await backend.setFilter(id, "b");
    await expect(backend.getFilteredLines(id, -1, 1)).rejects.toThrow(
      "non-negative integer",
    );
    await expect(backend.rowOfLine(id, Number.NaN)).rejects.toThrow(
      "non-negative integer",
    );
  });
});

describe("tokenize", () => {
  it("classifies keywords, strings, numbers, and comments", () => {
    const tokens = tokenize('let x = "hi" + 42; // note');
    const byClass = (cls: string) =>
      tokens.filter((token) => token.cls === cls).map((token) => token.text);
    expect(byClass("syn-keyword")).toEqual(["let"]);
    expect(byClass("syn-string")).toEqual(['"hi"']);
    expect(byClass("syn-number")).toEqual(["42"]);
    expect(byClass("syn-comment")).toEqual(["// note"]);
    expect(tokens.map((token) => token.text).join("")).toBe(
      'let x = "hi" + 42; // note',
    );
  });

  it("renders an over-long line plain instead of tokenizing it", () => {
    const line = `"key": ${"x".repeat(20_000)}`;
    expect(tokenize(line, "jsonc")).toEqual([{ text: line, cls: "" }]);
  });

  it("marks a JSONC property name without copying the line tail", () => {
    const tokens = tokenize('{"key"  : 1, "value"}', "jsonc");
    expect(
      tokens.filter((token) => token.cls === "syn-property").map((t) => t.text),
    ).toEqual(['"key"']);
  });
});

describe("memory backend images", () => {
  it("opens raster bytes as a read-only image document", async () => {
    const png = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a]);
    const backend = createMemoryBackend([
      { name: "photo.webp", path: "palim/photo.webp", text: "", bytes: png },
    ]);
    const stats = await backend.open("palim/photo.webp");
    expect(stats.kind).toBe("image");
    expect(stats.image_mime).toBe("image/webp");
    expect(stats.lines).toBe(0);
    expect(stats.bytes).toBe(png.length);
    expect(stats.dirty).toBe(false);
    expect(await backend.getLines(stats.id, 0, 10)).toEqual([]);
    const data = await backend.imageData(stats.id);
    expect(data.mime).toBe("image/webp");
    expect(data.dataUrl).toBe("data:image/webp;base64,iVBORw0K");
    await expect(backend.insert(stats.id, 0, 0, "x")).rejects.toThrow(
      "cannot be edited",
    );
    await expect(backend.save(stats.id)).rejects.toThrow("cannot be edited");
    const listed = await backend.listDocuments();
    expect(listed[0]?.kind).toBe("image");
  });
});

describe("memory backend file operations", () => {
  it("creates nested files and empty folders in the virtual tree", async () => {
    const backend = createMemoryBackend(seed("hello"));
    const file = await backend.createEntry("palim", "src/main.ts", false);
    expect(file).toBe("palim/src/main.ts");
    const folder = await backend.createEntry("palim", "empty", true);
    expect(folder).toBe("palim/empty");
    const listing = await backend.listDirectory("palim");
    expect(listing.entries.map((entry) => entry.name)).toContain("empty");
    expect(listing.entries.map((entry) => entry.name)).toContain("src");
    await expect(
      backend.createEntry("palim", "src/main.ts", false),
    ).rejects.toThrow("already exists");
    await expect(
      backend.createEntry("palim", "../escape.txt", false),
    ).rejects.toThrow("not a valid file name");
  });

  it("renames and moves open dirty documents with their path", async () => {
    const backend = createMemoryBackend(seed("hello"));
    const stats = await backend.open("palim/note.md");
    await backend.insert(stats.id, 0, 5, " world");
    const renamed = await backend.renameEntry("palim/note.md", "renamed.md");
    expect(renamed).toBe("palim/renamed.md");
    const after = await backend.activate(stats.id);
    expect(after.path).toBe("palim/renamed.md");
    expect(after.dirty).toBe(true);
    await backend.createEntry("palim", "docs", true);
    const moved = await backend.transferEntry(renamed, "palim/docs", false);
    expect(moved).toBe("palim/docs/renamed.md");
    expect((await backend.activate(stats.id)).path).toBe(moved);
    await expect(
      backend.renameEntry(moved, "a/b.md"),
    ).rejects.toThrow("not a valid file name");
  });

  it("copies with a uniquified name and refuses move conflicts", async () => {
    const backend = createMemoryBackend(seed("hello"));
    const copy = await backend.transferEntry("palim/note.md", "palim", true);
    expect(copy).toBe("palim/note copy.md");
    const copy2 = await backend.transferEntry("palim/note.md", "palim", true);
    expect(copy2).toBe("palim/note copy 2.md");
    await expect(
      backend.transferEntry(copy, "palim", false),
    ).resolves.toBe(copy);
    await backend.createEntry("palim", "other", true);
    await backend.createEntry("palim/other", "note.md", false);
    await expect(
      backend.transferEntry("palim/note.md", "palim/other", false),
    ).rejects.toThrow("already exists");
  });

  it("deletes entries and closes documents under them", async () => {
    const backend = createMemoryBackend(seed("hello"));
    await backend.open("palim/note.md");
    await backend.deleteEntries(["palim/note.md"]);
    expect(await backend.listDocuments()).toEqual([]);
    await expect(backend.revealEntry("palim")).rejects.toThrow(
      "not available",
    );
  });

  it("reorders documents and imports dropped files", async () => {
    const backend = createMemoryBackend(seed("hello"));
    const first = await backend.open("palim/note.md");
    const second = await backend.newDocument();
    const listed = await backend.reorderDocuments([second.id, first.id]);
    expect(listed.map((doc) => doc.id)).toEqual([second.id, first.id]);
    const { opened } = await backend.importFiles(null, [
      { path: "dropped.txt", file: new File(["hi"], "dropped.txt") },
    ]);
    expect(opened[0]?.name).toBe("dropped.txt");
    await backend.importFiles("palim", [
      { path: "inner.txt", file: new File(["x"], "inner.txt") },
    ]);
    const listing = await backend.listDirectory("palim");
    expect(listing.entries.map((entry) => entry.name)).toContain("inner.txt");
  });

  it("searches the folder tree respecting ignore files", async () => {
    const backend = createMemoryBackend();
    await backend.importFiles("proj", [
      { path: ".gitignore", file: new File(["ignored.txt\nbuild/\n"], ".gitignore") },
      { path: "src/main.ts", file: new File(["const needle = 1;\n"], "main.ts") },
      { path: "notes.md", file: new File(["a needle here\n"], "notes.md") },
      { path: "ignored.txt", file: new File(["needle ignored\n"], "ignored.txt") },
      { path: "build/out.txt", file: new File(["needle built\n"], "out.txt") },
      { path: ".hidden.txt", file: new File(["needle hidden\n"], ".hidden.txt") },
    ]);
    const result = await backend.searchFolder("proj", "needle", {
      caseSensitive: false,
      wholeWord: false,
    });
    expect(result.total).toBe(3);
    expect(result.files).toBe(3);
    expect(result.matches.map((match) => match.relativePath)).toEqual([
      ".hidden.txt",
      "notes.md",
      "src/main.ts",
    ]);
  });

  it("searches a subfolder as the root", async () => {
    const backend = createMemoryBackend();
    await backend.importFiles("proj", [
      { path: "src/main.ts", file: new File(["const needle = 1;\n"], "main.ts") },
      { path: "src/nested/deep.ts", file: new File(["// needle deep\n"], "deep.ts") },
      { path: "notes.md", file: new File(["a needle here\n"], "notes.md") },
    ]);
    const result = await backend.searchFolder("proj/src", "needle", {
      caseSensitive: false,
      wholeWord: false,
    });
    expect(result.total).toBe(2);
    expect(result.matches.map((match) => match.relativePath)).toEqual([
      "main.ts",
      "nested/deep.ts",
    ]);
    expect(result.matches.map((match) => match.path)).toEqual([
      "proj/src/main.ts",
      "proj/src/nested/deep.ts",
    ]);
  });

  it("folder search sees unsaved edits, not the saved file", async () => {
    const backend = createMemoryBackend(seed("saved needle\n"));
    const stats = await backend.open("palim/note.md");
    await backend.insert(stats.id, 0, 0, "unsaved ");
    const result = await backend.searchFolder("palim", "unsaved", {
      caseSensitive: true,
      wholeWord: false,
    });
    expect(result.total).toBe(1);
    expect(result.matches[0]?.preview).toBe("unsaved saved needle");
    await expect(
      backend.searchFolder("missing", "x", {
        caseSensitive: true,
        wholeWord: false,
      }),
    ).rejects.toThrow("is not a directory");
  });
});
