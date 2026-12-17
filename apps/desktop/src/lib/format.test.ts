/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";

import {
  charLength,
  clamp,
  fileName,
  fuzzyRank,
  selectionRange,
  windowLines,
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

  it("bounds the lazy line window to 25-50 lines", () => {
    expect(windowLines(10)).toBe(25);
    expect(windowLines(25)).toBe(25);
    expect(windowLines(40)).toBe(40);
    expect(windowLines(50)).toBe(50);
    expect(windowLines(200)).toBe(50);
    expect(windowLines(Number.NaN)).toBe(40);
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

describe("fuzzyRank", () => {
  const labels = ["open palette", "palette", "save file"];
  const rank = (query: string): string[] =>
    fuzzyRank(query, labels, (label) => label);

  it("keeps order on an empty query and drops misses", () => {
    expect(rank("")).toEqual(labels);
    expect(rank("xyz")).toEqual([]);
  });

  it("prefers the tighter match", () => {
    expect(rank("pal")[0]).toBe("palette");
  });

  it("matches a subsequence case-insensitively", () => {
    expect(rank("OP")).toContain("open palette");
    expect(rank("po")).not.toContain("open palette");
  });
});
