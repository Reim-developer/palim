/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Database panel commands over Tauri IPC. Rust DTOs are
 * snake_case, normalized here once, so the panel and its
 * store only ever see the camelCase backend contract. The
 * database is opened read-only in Rust; nothing here can
 * write to it. */

import type {
  Backend,
  DbCell,
  DbPage,
  DbParam,
  DbSchema,
  DbSchemaObject,
  DbSummary,
} from "./types";
import type { Invoke } from "./tauri-lsp";

type DbCellDto =
  | { kind: "null" }
  | { kind: "integer"; value: number }
  | { kind: "real"; value: number }
  | { kind: "text"; value: string; bytes: number; truncated: boolean }
  | { kind: "blob"; preview_hex: string; bytes: number; truncated: boolean };

interface DbPageDto {
  columns: string[];
  rows: DbCellDto[][];
  offset: number;
  limit: number;
  has_more: boolean;
  truncated: boolean;
}

interface DbSchemaObjectDto {
  kind: string;
  name: string;
  table_name: string;
  sql: string | null;
  sql_truncated: boolean;
}

interface DbSchemaDto {
  tables: DbSchemaObjectDto[];
  views: DbSchemaObjectDto[];
  indexes: DbSchemaObjectDto[];
  triggers: DbSchemaObjectDto[];
  truncated: boolean;
}

interface DbSummaryDto {
  id: number;
  name: string;
  path: string;
  schema: DbSchemaDto;
}

function normalizeCell(dto: DbCellDto): DbCell {
  if (dto.kind === "blob") {
    return {
      kind: "blob",
      previewHex: dto.preview_hex,
      bytes: dto.bytes,
      truncated: dto.truncated,
    };
  }
  return dto;
}

function normalizePage(dto: DbPageDto): DbPage {
  return {
    columns: dto.columns,
    rows: dto.rows.map((row) => row.map(normalizeCell)),
    offset: dto.offset,
    limit: dto.limit,
    hasMore: dto.has_more,
    truncated: dto.truncated,
  };
}

function normalizeSchemaObject(dto: DbSchemaObjectDto): DbSchemaObject {
  return {
    kind: dto.kind,
    name: dto.name,
    tableName: dto.table_name,
    sql: dto.sql,
    sqlTruncated: dto.sql_truncated,
  };
}

function normalizeSchema(dto: DbSchemaDto): DbSchema {
  return {
    tables: dto.tables.map(normalizeSchemaObject),
    views: dto.views.map(normalizeSchemaObject),
    indexes: dto.indexes.map(normalizeSchemaObject),
    triggers: dto.triggers.map(normalizeSchemaObject),
    truncated: dto.truncated,
  };
}

function normalizeSummary(dto: DbSummaryDto): DbSummary {
  return {
    id: dto.id,
    name: dto.name,
    path: dto.path,
    schema: normalizeSchema(dto.schema),
  };
}

export function createDatabaseBackend(
  invoke: Invoke,
): Pick<
  Backend,
  "dbPickOpen" | "dbOpen" | "dbClose" | "dbTablePage" | "dbQuery"
> {
  const backend: Pick<
    Backend,
    "dbPickOpen" | "dbOpen" | "dbClose" | "dbTablePage" | "dbQuery"
  > = {
    async dbPickOpen(): Promise<DbSummary | null> {
      const path = await invoke<string | null>("pick_open_file");
      return path === null ? null : backend.dbOpen(path);
    },
    async dbOpen(path: string): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_open", { path }),
      );
    },
    async dbClose(id: number): Promise<void> {
      await invoke("db_close", { id });
    },
    async dbTablePage(
      id: number,
      table: string,
      offset: number,
      limit: number,
    ): Promise<DbPage> {
      return normalizePage(
        await invoke<DbPageDto>("db_table_page", {
          id,
          table,
          offset,
          limit,
        }),
      );
    },
    async dbQuery(
      id: number,
      sql: string,
      params: DbParam[],
      offset: number,
      limit: number,
    ): Promise<DbPage> {
      return normalizePage(
        await invoke<DbPageDto>("db_query", {
          id,
          sql,
          params,
          offset,
          limit,
        }),
      );
    },
  };
  return backend;
}
