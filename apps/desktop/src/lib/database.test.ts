/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import { cellText, modeLabel, pageLabel } from "@/lib/database";
import type { DbPage } from "@palim/editor-core";

describe("cellText", () => {
  it("renders scalars and null", () => {
    expect(cellText({ kind: "null" })).toBe("NULL");
    expect(cellText({ kind: "integer", value: 42 })).toBe("42");
    expect(cellText({ kind: "real", value: 1.5 })).toBe("1.5");
  });

  it("makes truncation visible with the true length", () => {
    expect(
      cellText({ kind: "text", value: "abc", bytes: 9000, truncated: true }),
    ).toBe("abc... (9000 bytes)");
    expect(
      cellText({
        kind: "blob",
        previewHex: "ab",
        bytes: 4096,
        truncated: true,
      }),
    ).toContain("4096 bytes");
  });
});

describe("pageLabel", () => {
  const page = (rows: number, offset: number, hasMore: boolean): DbPage => ({
    columns: ["id"],
    rows: Array.from({ length: rows }, () => [
      { kind: "integer", value: 1 } as const,
    ]),
    offset,
    limit: 100,
    hasMore,
    truncated: false,
  });

  it("labels ranges and empty pages", () => {
    expect(pageLabel(page(0, 0, false))).toBe("No rows");
    expect(pageLabel(page(100, 100, true))).toBe(
      "Rows 101-200, more available",
    );
    expect(pageLabel(page(50, 200, false))).toBe("Rows 201-250");
  });
});

describe("modeLabel", () => {
  it("names engine, access, and transaction state once", () => {
    expect(
      modeLabel({ kind: "sqlite", writable: false, inTransaction: false }),
    ).toBe("SQLite · read-only");
    expect(
      modeLabel({ kind: "postgres", writable: true, inTransaction: true }),
    ).toBe("PostgreSQL · writable · in transaction");
  });
});
