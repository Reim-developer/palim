/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";

import { extractOutline, outlineLanguage } from "@/lib/outline";

describe("outlineLanguage", () => {
  it("maps Python, JavaScript, and TypeScript extensions", () => {
    expect(outlineLanguage("a/b.py")).toBe("python");
    expect(outlineLanguage("a.mjs")).toBe("javascript");
    expect(outlineLanguage("a.ts")).toBe("typescript");
    expect(outlineLanguage("a.tsx")).toBe("tsx");
    expect(outlineLanguage("a.jsx")).toBe("tsx");
  });

  it("reports no grammar for other file types", () => {
    expect(outlineLanguage("a.rs")).toBeNull();
    expect(outlineLanguage("README")).toBeNull();
    expect(outlineLanguage(null)).toBeNull();
  });
});

describe("extractOutline (tree-sitter)", () => {
  it("finds Python classes and nested methods, not comments", async () => {
    const outline = await extractOutline(
      [
        "# def ghost():",
        "class Editor:",
        "    def open(self):",
        "        pass",
        "",
        "def main():",
        "    pass",
      ].join("\n"),
      "editor.py",
    );
    expect(outline?.map((entry) => entry.label)).toEqual([
      "Editor",
      "open",
      "main",
    ]);
    expect(outline?.[1]?.level).toBe(2);
    expect(outline?.map((entry) => entry.kind)).toEqual([
      "class",
      "method",
      "function",
    ]);
  });

  it("finds JavaScript functions, classes, and methods", async () => {
    const outline = await extractOutline(
      [
        "// function ghost() {}",
        "export function open() {}",
        "const save = () => {};",
        "class Buffer {",
        "  insert() {}",
        "}",
        "const MAX_LINES = 10000;",
      ].join("\n"),
      "editor.js",
    );
    expect(outline?.map((entry) => entry.label)).toEqual([
      "open",
      "save",
      "Buffer",
      "insert",
      "MAX_LINES",
    ]);
    expect(outline?.map((entry) => entry.kind)).toEqual([
      "function",
      "function",
      "class",
      "method",
      "constant",
    ]);
  });

  it("finds TypeScript interfaces, types, and signatures", async () => {
    const outline = await extractOutline(
      [
        "export interface Backend {",
        "  open(path: string): void;",
        "}",
        "export class Memory implements Backend {",
        "  open(path: string): void {}",
        "}",
        "export function boot(): void {}",
      ].join("\n"),
      "backend.ts",
    );
    expect(outline?.map((entry) => entry.label)).toContain("Backend");
    expect(outline?.map((entry) => entry.label)).toContain("Memory");
    expect(outline?.map((entry) => entry.label)).toContain("boot");
    expect(
      outline?.find((entry) => entry.label === "Backend")?.kind,
    ).toBe("interface");
    expect(outline?.find((entry) => entry.label === "Memory")?.kind).toBe(
      "class",
    );
  });

  it("returns null without a grammar instead of guessing", async () => {
    expect(await extractOutline("fn main() {}", "main.rs")).toBeNull();
  });
});
