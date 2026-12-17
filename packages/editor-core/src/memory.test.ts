/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import { SAMPLE_DOCS, createMemoryBackend } from "./memory";
import { tokenize } from "./tokenize";
import type { SampleDoc } from "./types";

const seed = (text: string): SampleDoc[] => [
  { name: "note.md", path: "palim/note.md", text },
];

/** Id of the first seeded document. */
const firstId = (backend: ReturnType<typeof createMemoryBackend>): number =>
  backend.docs[0]?.id ?? 0;

describe("memory backend", () => {
  it("seeds the sample documents and reports stats", async () => {
    const backend = createMemoryBackend();
    expect(backend.kind).toBe("memory");
    expect(backend.docs.map((doc) => doc.name)).toEqual([
      "welcome.md",
      "incident.sql",
    ]);
    const stats = await backend.open("palim/welcome.md");
    expect(stats.path).toBe("palim/welcome.md");
    expect(stats.dirty).toBe(false);
    expect(stats.can_undo).toBe(false);
    expect(stats.encoding).toBe("UTF-8");
    expect(stats.line_ending).toBe("LF");
    expect(stats.lines).toBe(SAMPLE_DOCS[0]?.text.split("\n").length);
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
    expect(stats.can_redo).toBe(true);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abc"]);
    stats = await backend.redo(firstId(backend));
    expect(stats.can_undo).toBe(true);
    expect(await backend.getLines(firstId(backend), 0, 1)).toEqual(["abcd"]);
    /* A fresh edit clears the redo stack. */
    await backend.undo(firstId(backend));
    await backend.insert(firstId(backend), 0, 0, "z");
    stats = await backend.redo(firstId(backend));
    expect(stats.can_redo).toBe(false);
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
    expect(await backend.find(firstId(backend), "foo")).toEqual([
      { line: 0, column: 0, offset: 0 },
      { line: 0, column: 8, offset: 8 },
      { line: 1, column: 4, offset: 4 },
    ]);
    expect(await backend.find(firstId(backend), "")).toEqual([]);
    expect(await backend.find(firstId(backend), "missing")).toEqual([]);
  });

  it("counts columns in code points, not UTF-16 units", async () => {
    const backend = createMemoryBackend(seed("a\u{1F600}b foo"));
    const matches = await backend.find(firstId(backend), "foo");
    expect(matches[0]?.column).toBe(4);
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
    expect(stats.detection).toBe("chosen by user");
    expect(stats.dirty).toBe(true);
    await backend.save(firstId(backend));
    stats = await backend.setEncoding(firstId(backend), "UTF-8", "reopen");
    expect(stats.encoding).toBe("UTF-8");
    expect(stats.dirty).toBe(false);
    stats = await backend.setLineEnding(firstId(backend), "CRLF");
    expect(stats.line_ending).toBe("CRLF");
    expect(stats.dirty).toBe(true);
  });

  it("loads user and workspace settings documents", async () => {
    const backend = createMemoryBackend();
    const files = await backend.loadSettings("palim/welcome.md");
    expect(files.user.path).toBe("~/.palim/settings.json");
    expect(files.workspace.path).toBe("palim/.palim/settings.json");
    expect(files.user.text).toContain('"keyBindings"');
    expect(files.workspace.text).toContain("override");
  });

  it("writes settings and opens them as scoped documents", async () => {
    const backend = createMemoryBackend();
    const written = await backend.writeSettings(
      "workspace",
      '{ "keyBindings": [{ "command": "save", "keys": "ctrl+w" }] }',
      "palim/welcome.md",
    );
    expect(written.exists).toBe(true);
    const opened = await backend.open(written.path);
    expect(opened.path).toBe("palim/.palim/settings.json");
    expect(backend.docs.map((doc) => doc.name)).toContain(
      "settings.json (Workspace)",
    );
    expect((await backend.getLines(opened.id, 0, 1))[0]).toContain("ctrl+w");

    /* Editing then saving the settings document persists it. */
    await backend.insert(opened.id, 0, 0, "// edited\n");
    await backend.save(opened.id);
    const reloaded = await backend.loadSettings("palim/welcome.md");
    expect(reloaded.workspace.text).toContain("// edited");
  });

  it("keeps documents independent across activate and open", async () => {
    const backend = createMemoryBackend();
    await backend.insert(firstId(backend), 0, 0, "edited ");
    const sql = await backend.activate(backend.docs[1]?.id ?? 0);
    expect(sql.path).toBe("palim/incident.sql");
    expect(sql.dirty).toBe(false);
    const welcome = await backend.activate(firstId(backend));
    expect(welcome.dirty).toBe(true);
    const opened = await backend.open("notes/scratch.txt");
    expect(opened.path).toBe("notes/scratch.txt");
    expect(backend.docs.map((doc) => doc.name)).toContain("scratch.txt");
    expect(await backend.getLines(opened.id, 0, 1)).toEqual([""]);
  });
  it("opens the same path once and activates the existing tab", async () => {
    const backend = createMemoryBackend();
    const again = await backend.open("palim/welcome.md");
    expect(again.id).toBe(firstId(backend));
    expect(backend.docs).toHaveLength(2);
  });

  it("lists the seeded workspace one level at a time", async () => {
    const backend = createMemoryBackend();
    const root = await backend.workspace();
    expect(root?.path).toBe("palim");
    expect(root?.entries.map((entry) => entry.name)).toEqual([
      ".palim",
      "incident.sql",
      "welcome.md",
    ]);
    expect(root?.entries[0]?.isDirectory).toBe(true);
    expect(root?.truncated).toBe(false);
    const nested = await backend.listDirectory("palim/.palim");
    expect(nested.entries.map((entry) => entry.path)).toEqual([
      "palim/.palim/settings.json",
    ]);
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
      backend.saveAs(second.id, "palim/welcome.md"),
    ).rejects.toThrow("already open");
  });

  it("closes documents by id and lists the rest in tab order", async () => {
    const backend = createMemoryBackend();
    const untitled = await backend.newDocument();
    const remaining = await backend.close(firstId(backend), true);
    expect(remaining.map((doc) => doc.name)).toEqual([
      "incident.sql",
      "Untitled-1",
    ]);
    await expect(backend.activate(999)).rejects.toThrow("not open");
    expect((await backend.listDocuments()).map((doc) => doc.id)).toContain(
      untitled.id,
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
});
