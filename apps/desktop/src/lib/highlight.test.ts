/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";

import { highlightLines } from "@/lib/highlight";
import type { SyntaxSpan } from "@/lib/segments";

function classesAt(
  spans: SyntaxSpan[][] | null,
  line: number,
  text: string,
  needle: string,
): string[] {
  const start = text.indexOf(needle);
  return (spans?.[line] ?? [])
    .filter((span) => span.start <= start && span.end >= start + needle.length)
    .map((span) => span.className);
}

describe("highlightLines (tree-sitter)", () => {
  it("highlights Python keywords, strings, and definitions", async () => {
    const lines = ["class Editor:", '    name = "palim"  # sheet'];
    const spans = await highlightLines(lines, "editor.py");
    expect(classesAt(spans, 0, lines[0] ?? "", "class")).toContain(
      "syn-keyword",
    );
    expect(classesAt(spans, 1, lines[1] ?? "", '"palim"')).toContain(
      "syn-string",
    );
    expect(classesAt(spans, 1, lines[1] ?? "", "# sheet")).toContain(
      "syn-comment",
    );
  });

  it("does not tint keywords inside JavaScript strings", async () => {
    const lines = ['const label = "function class";', "function open() {}"];
    const spans = await highlightLines(lines, "editor.js");
    expect(classesAt(spans, 0, lines[0] ?? "", "function")).toEqual([
      "syn-string",
    ]);
    expect(classesAt(spans, 1, lines[1] ?? "", "function")).toContain(
      "syn-keyword",
    );
    expect(classesAt(spans, 1, lines[1] ?? "", "open")).toContain(
      "syn-function",
    );
  });

  it("highlights TypeScript types", async () => {
    const lines = ["interface Backend { open(path: string): void; }"];
    const spans = await highlightLines(lines, "backend.ts");
    expect(classesAt(spans, 0, lines[0] ?? "", "string")).toContain(
      "syn-type",
    );
  });

  it("returns null without a grammar", async () => {
    expect(await highlightLines(["fn main() {}"], "main.rs")).toBeNull();
  });
});
