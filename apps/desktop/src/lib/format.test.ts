/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";

import {
  charLength,
  clamp,
  extractOutline,
  fileName,
  fuzzyScore,
  selectionRange,
} from "@/lib/format";

describe("charLength and clamp", () => {
  it("counts code points, not UTF-16 units", () => {
    expect(charLength("aé😀b")).toBe(4);
    expect(charLength("")).toBe(0);
  });

  it("clamps into the inclusive range", () => {
    expect(clamp(5, 0, 10)).toBe(5);
    expect(clamp(-1, 0, 10)).toBe(0);
    expect(clamp(11, 0, 10)).toBe(10);
  });
});

describe("fileName", () => {
  it("takes the last segment of either separator style", () => {
    expect(fileName("/home/user/note.md")).toBe("note.md");
    expect(fileName("C:\\Users\\user\\note.md")).toBe("note.md");
    expect(fileName("note.md")).toBe("note.md");
  });
});

describe("selectionRange", () => {
  it("is null without an anchor or with a collapsed selection", () => {
    expect(selectionRange(null, { line: 0, column: 3 })).toBeNull();
    expect(
      selectionRange({ line: 1, column: 2 }, { line: 1, column: 2 }),
    ).toBeNull();
  });

  it("orders anchor and cursor either way round", () => {
    const forward = selectionRange(
      { line: 0, column: 1 },
      { line: 2, column: 0 },
    );
    const backward = selectionRange(
      { line: 2, column: 0 },
      { line: 0, column: 1 },
    );
    expect(forward).toEqual(backward);
    expect(forward?.start).toEqual({ line: 0, column: 1 });
    expect(forward?.end).toEqual({ line: 2, column: 0 });
  });
});

describe("extractOutline", () => {
  it("collects markdown headings with their level", () => {
    const outline = extractOutline(["# Title", "text", "### Deep"]);
    expect(outline).toEqual([
      { line: 0, level: 1, kind: "§", label: "Title" },
      { line: 2, level: 3, kind: "§", label: "Deep" },
    ]);
  });

  it("collects Rust-style definitions and ignores other lines", () => {
    const outline = extractOutline([
      "pub fn open(path: &Path) {}",
      "struct PieceTable;",
      "let value = 1;",
      "impl PieceTable {}",
    ]);
    expect(outline.map((entry) => entry.label)).toEqual([
      "open",
      "PieceTable",
      "PieceTable",
    ]);
    expect(outline.every((entry) => entry.kind === "ƒ")).toBe(true);
  });
});

describe("fuzzyScore", () => {
  it("scores an empty query as neutral and a miss as -1", () => {
    expect(fuzzyScore("", "anything")).toBe(0);
    expect(fuzzyScore("xyz", "palette")).toBe(-1);
  });

  it("prefers a direct substring, earlier first", () => {
    expect(fuzzyScore("pal", "palette")).toBeGreaterThan(
      fuzzyScore("pal", "open palette"),
    );
  });

  it("matches a subsequence case-insensitively", () => {
    expect(fuzzyScore("OP", "open palette")).toBeGreaterThan(0);
    expect(fuzzyScore("po", "open palette")).toBe(-1);
  });
});
