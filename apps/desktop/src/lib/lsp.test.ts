/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import {
  applySummaryText,
  hoverPlainText,
  mergeApplySummaries,
  locationFileName,
  signatureSegments,
  stripSnippet,
  wordRangeAt,
} from "@/lib/lsp";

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

describe("signatureSegments", () => {
  it("splits the label around the active parameter", () => {
    const help = {
      signatures: [{
        label: "greet(name: str, punct: str)",
        documentation: null,
        parameters: [
          { label: "name: str", start: 6, end: 15, documentation: null },
          { label: "punct: str", start: 17, end: 27, documentation: null },
        ],
      }],
      activeSignature: 0,
      activeParameter: 1,
    };
    expect(signatureSegments(help)).toEqual({
      before: "greet(name: str, ",
      active: "punct: str",
      after: ")",
    });
    expect(signatureSegments({ ...help, activeParameter: null }).active).toBe("");
  });
});

describe("applySummaryText", () => {
  it("reports edits, files, and saved files once", () => {
    expect(applySummaryText("Renamed", { files: 2, edits: 5, savedFiles: 1 }))
      .toBe("Renamed: 5 edits in 2 files; 1 saved to disk, open files unsaved");
    expect(applySummaryText("Renamed", { files: 0, edits: 0, savedFiles: 0 }))
      .toBe("Renamed: no changes");
  });
});

describe("locationFileName", () => {
  it("keeps only the file name", () => {
    expect(locationFileName("/home/user/main.py")).toBe("main.py");
    expect(locationFileName("C:\\code\\main.ts")).toBe("main.ts");
  });
});

describe("mergeApplySummaries", () => {
  it("adds both halves of an edit-plus-command action", () => {
    expect(
      mergeApplySummaries(
        { files: 1, edits: 2, savedFiles: 0 },
        { files: 2, edits: 3, savedFiles: 1 },
      ),
    ).toEqual({ files: 3, edits: 5, savedFiles: 1 });
  });
});
