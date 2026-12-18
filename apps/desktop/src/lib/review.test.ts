/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import { conflictsOf, parseProposal, resolutionsComplete } from "./review";

describe("parseProposal", () => {
  it("parses a full proposal", () => {
    const parsed = parseProposal(
      JSON.stringify({
        title: "Rename",
        precondition: "ab".repeat(32),
        edits: [{ start: 0, end: 3, expected: "old", replacement: "new" }],
      }),
    );
    expect(parsed.title).toBe("Rename");
    expect(parsed.edits).toHaveLength(1);
  });

  it("refuses missing fields instead of defaulting them", () => {
    expect(() =>
      parseProposal(
        '{"edits":[{"start":1,"end":1,"expected":"","replacement":"x"}]}',
      ),
    ).toThrow("title");
    expect(() =>
      parseProposal(
        '{"title":"x","edits":[{"start":1,"end":1,"expected":"","replacement":"x"}]}',
      ),
    ).toThrow("precondition");
    expect(() =>
      parseProposal(
        '{"title":"x","precondition":null,"extra":1,"edits":[{"start":1,"end":1,"expected":"","replacement":"x"}]}',
      ),
    ).toThrow("unknown field");
    expect(() =>
      parseProposal(
        '{"title":"  ","precondition":null,"edits":[{"start":1,"end":1,"expected":"","replacement":"x"}]}',
      ),
    ).toThrow("title");
  });

  it("refuses oversized proposals", () => {
    const huge = JSON.stringify({
      title: "x",
      precondition: null,
      edits: [
        {
          start: 0,
          end: 0,
          expected: "",
          replacement: "x".repeat(2 * 1024 * 1024 + 1),
        },
      ],
    });
    expect(() => parseProposal(huge)).toThrow("too large");
  });

  it("rejects malformed proposals with a reason", () => {
    expect(() => parseProposal("nope")).toThrow("not valid JSON");
    expect(() =>
      parseProposal('{"title":"x","precondition":null,"edits":[]}'),
    ).toThrow("non-empty edits");
    expect(() =>
      parseProposal(
        '{"title":"x","precondition":null,"edits":[{"start":5,"end":2,"expected":"","replacement":""}]}',
      ),
    ).toThrow("start <= end");
    expect(() =>
      parseProposal(
        '{"title":"x","precondition":null,"edits":[{"start":0,"end":1,"expected":""}]}',
      ),
    ).toThrow("expected and replacement");
  });
});

describe("resolutionsComplete", () => {
  it("needs one resolution per conflict", () => {
    expect(resolutionsComplete(0, [])).toBe(true);
    expect(resolutionsComplete(2, [{ kind: "ours" }, null])).toBe(false);
    expect(
      resolutionsComplete(2, [{ kind: "ours" }, { kind: "custom", custom: "" }]),
    ).toBe(true);
  });
});

describe("conflictsOf", () => {
  it("keeps conflict segments in order", () => {
    const segments = [
      { kind: "stable" as const, text: "a", truncated: false, bytes: 1 },
      {
        kind: "conflict" as const,
        index: 0,
        base: "",
        baseTruncated: false,
        baseBytes: 0,
        ours: "o",
        oursTruncated: false,
        oursBytes: 1,
        theirs: "t",
        theirsTruncated: false,
        theirsBytes: 1,
      },
    ];
    expect(conflictsOf(segments)).toHaveLength(1);
    expect(conflictsOf(segments)[0]?.index).toBe(0);
  });
});
