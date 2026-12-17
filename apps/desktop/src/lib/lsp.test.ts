/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import { hoverPlainText, stripSnippet, wordRangeAt } from "@/lib/lsp";

describe("stripSnippet", () => {
  it("flattens tab stops and placeholders", () => {
    expect(stripSnippet("append($1)")).toBe("append()");
    expect(stripSnippet("print(${1:value})$0")).toBe("print(value)");
    expect(stripSnippet("${1|one,two|}")).toBe("one");
    expect(stripSnippet("plain")).toBe("plain");
  });
});

describe("wordRangeAt", () => {
  it("spans the word around the cursor", () => {
    expect(wordRangeAt("xs.append", 5)).toEqual({ start: 3, end: 9 });
    expect(wordRangeAt("xs.", 3)).toEqual({ start: 3, end: 3 });
    expect(wordRangeAt("", 0)).toEqual({ start: 0, end: 0 });
  });
});

describe("hoverPlainText", () => {
  it("drops fence markers, keeps code", () => {
    expect(hoverPlainText("```python\ndef f() -> int\n```\n\nDocs.")).toBe(
      "def f() -> int\n\nDocs.",
    );
  });
});
