/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";

import { buildLineSegments } from "@/lib/segments";
import type { LineBodyInput, LineSegment } from "@/lib/segments";

function input(overrides: Partial<LineBodyInput>): LineBodyInput {
  return {
    text: "hello",
    lineNo: 0,
    cursor: { line: 0, column: 0 },
    selection: null,
    matches: [],
    matchQuery: "",
    ...overrides,
  };
}

function textOf(segments: LineSegment[]): string {
  return segments
    .filter((segment) => segment.kind === "text")
    .map((segment) => (segment.kind === "text" ? segment.text : ""))
    .join("");
}

describe("buildLineSegments", () => {
  it("splices the caret in at the cursor column", () => {
    const segments = buildLineSegments(
      input({ cursor: { line: 0, column: 2 } }),
    );
    expect(segments.map((segment) => segment.kind)).toEqual([
      "text",
      "caret",
      "text",
    ]);
    expect(textOf(segments)).toBe("hello");
  });

  it("omits the caret on other lines and clamps it to the line end", () => {
    const other = buildLineSegments(input({ cursor: { line: 3, column: 0 } }));
    expect(other.some((segment) => segment.kind === "caret")).toBe(false);
    const clamped = buildLineSegments(
      input({ cursor: { line: 0, column: 99 } }),
    );
    expect(clamped.at(-1)).toEqual({ kind: "caret" });
  });

  it("marks the selected columns on a single line", () => {
    const segments = buildLineSegments(
      input({
        selection: {
          start: { line: 0, column: 1 },
          end: { line: 0, column: 3 },
        },
        cursor: { line: 9, column: 0 },
      }),
    );
    const selected = segments.filter(
      (segment) =>
        segment.kind === "text" && segment.className.includes("sel"),
    );
    expect(textOf(selected)).toBe("el");
  });

  it("marks find matches only on their line and with a query", () => {
    const matches = [{ line: 0, column: 0, offset: 0 }];
    const marked = buildLineSegments(
      input({ matches, matchQuery: "he", cursor: { line: 9, column: 0 } }),
    );
    expect(
      marked.some(
        (segment) =>
          segment.kind === "text" && segment.className.includes("match"),
      ),
    ).toBe(true);
    const unmarked = buildLineSegments(
      input({ matches, matchQuery: "", cursor: { line: 9, column: 0 } }),
    );
    expect(
      unmarked.some(
        (segment) =>
          segment.kind === "text" && segment.className.includes("match"),
      ),
    ).toBe(false);
  });

  it("carries diagnostic class and message as the segment title", () => {
    const segments = buildLineSegments(
      input({
        cursor: { line: 9, column: 0 },
        diagnostics: [
          {
            severity: "error",
            message: "Unknown field",
            start: 0,
            end: 2,
            line: 0,
            column: 0,
            endLine: 0,
            endColumn: 2,
          },
        ],
      }),
    );
    const flagged = segments.find(
      (segment) =>
        segment.kind === "text" && segment.className.includes("diag-error"),
    );
    expect(flagged).toMatchObject({ text: "he", title: "Unknown field" });
  });

  it("renders an empty line as one space unless the caret is on it", () => {
    expect(
      buildLineSegments(input({ text: "", cursor: { line: 9, column: 0 } })),
    ).toEqual([{ kind: "text", text: " ", className: "" }]);
    expect(buildLineSegments(input({ text: "" }))).toEqual([
      { kind: "caret" },
    ]);
  });

  it("keeps code points intact around the caret", () => {
    const segments = buildLineSegments(
      input({ text: "a😀b", cursor: { line: 0, column: 2 } }),
    );
    expect(textOf(segments)).toBe("a😀b");
    const caret = segments.findIndex((segment) => segment.kind === "caret");
    expect(textOf(segments.slice(0, caret))).toBe("a😀");
  });
});
