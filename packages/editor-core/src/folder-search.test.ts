/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import { searchEntries } from "./folder-search";
import type { FolderSearchEntry } from "./folder-search";

const entries: FolderSearchEntry[] = [
  {
    path: "proj/src/main.rs",
    relativePath: "src/main.rs",
    text: "fn main() {\n    let needle = 1;\n    NEEDLE again\n}\n",
  },
  {
    path: "proj/notes.md",
    relativePath: "notes.md",
    text: "a needle here\nneedles plural\n",
  },
];

describe("folder search", () => {
  it("finds matches across files, sorted, with previews", () => {
    const result = searchEntries(entries, "needle", {
      caseSensitive: false,
      wholeWord: false,
    });
    expect(result.total).toBe(4);
    expect(result.files).toBe(2);
    expect(result.truncated).toBe(false);
    expect(result.matches.map((match) => match.relativePath)).toEqual([
      "notes.md",
      "notes.md",
      "src/main.rs",
      "src/main.rs",
    ]);
    const first = result.matches[2];
    expect(first?.line).toBe(1);
    expect(first?.column).toBe(8);
    expect(first?.endColumn).toBe(14);
    expect(first?.preview).toBe("let needle = 1;");
    expect(first?.previewColumn).toBe(4);
  });

  it("case and whole word narrow matches", () => {
    expect(
      searchEntries(entries, "needle", {
        caseSensitive: true,
        wholeWord: false,
      }).total,
    ).toBe(3);
    expect(
      searchEntries(entries, "needle", {
        caseSensitive: false,
        wholeWord: true,
      }).total,
    ).toBe(3);
  });

  it("columns count characters, not UTF-16 units", () => {
    const result = searchEntries(
      [{ path: "a.txt", relativePath: "a.txt", text: "🎉 needle" }],
      "needle",
      { caseSensitive: true, wholeWord: false },
    );
    expect(result.matches[0]?.column).toBe(2);
  });

  it("empty query matches nothing", () => {
    const result = searchEntries(entries, "", {
      caseSensitive: false,
      wholeWord: false,
    });
    expect(result.total).toBe(0);
    expect(result.matches).toEqual([]);
  });
});
