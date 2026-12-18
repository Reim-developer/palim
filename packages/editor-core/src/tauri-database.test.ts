/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import { createMemoryBackend } from "./memory";
import { createDatabaseBackend } from "./tauri-database";
import type { Invoke } from "./tauri-lsp";

/* The database commands return snake_case DTOs; the backend
 * contract is camelCase. Normalization happens in the Tauri
 * adapter only, so no snake_case reaches the panel or store. */
describe("createDatabaseBackend", () => {
  it("normalizes summary and page DTOs to camelCase", async () => {
    const calls: [string, Record<string, unknown> | undefined][] = [];
    const invoke: Invoke = async <T>(
      command: string,
      args?: Record<string, unknown>,
    ): Promise<T> => {
      calls.push([command, args]);
      if (command === "db_open") {
        return {
          id: 3,
          name: "app.db",
          path: "/tmp/app.db",
          schema: {
            tables: [
              {
                kind: "table",
                name: "users",
                table_name: "users",
                sql: "CREATE TABLE users (id INTEGER)",
                sql_truncated: false,
              },
            ],
            views: [],
            indexes: [],
            triggers: [],
            truncated: false,
          },
        } as T;
      }
      return {
        columns: ["id", "data"],
        rows: [
          [
            { kind: "integer", value: 1 },
            {
              kind: "blob",
              preview_hex: "ab",
              bytes: 4096,
              truncated: true,
            },
          ],
        ],
        offset: 0,
        limit: 100,
        has_more: true,
        truncated: true,
      } as T;
    };
    const backend = createDatabaseBackend(invoke);

    const summary = await backend.dbOpen("/tmp/app.db");
    expect(summary.schema.tables[0]?.tableName).toBe("users");
    expect(summary.schema.tables[0]?.sqlTruncated).toBe(false);

    const page = await backend.dbTablePage(3, "users", 0, 100);
    expect(page.hasMore).toBe(true);
    expect(page.truncated).toBe(true);
    expect(page.rows[0]?.[1]).toEqual({
      kind: "blob",
      previewHex: "ab",
      bytes: 4096,
      truncated: true,
    });
    expect(calls).toEqual([
      ["db_open", { path: "/tmp/app.db" }],
      ["db_table_page", { id: 3, table: "users", offset: 0, limit: 100 }],
    ]);
  });

  it("returns null when the picker is cancelled", async () => {
    const invoke: Invoke = async <T>(): Promise<T> => null as T;
    const backend = createDatabaseBackend(invoke);
    expect(await backend.dbPickOpen(false)).toBeNull();
  });
});

describe("memory backend database stub", () => {
  it("reports the desktop capability instead of faking a database", async () => {
    const backend = createMemoryBackend();
    await expect(backend.dbPickOpen(false)).rejects.toThrow(
      "Database browsing is available in the desktop app",
    );
    await expect(backend.dbOpen("/tmp/app.db")).rejects.toThrow(
      "Database browsing is available in the desktop app",
    );
  });
});
