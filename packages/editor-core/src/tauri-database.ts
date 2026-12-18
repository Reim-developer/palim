/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Database panel commands over Tauri IPC. Rust DTOs are
 * snake_case, normalized here once, so the panel and its
 * store only ever see the camelCase backend contract.
 * Read-only is the default in Rust; write mode is opened
 * or connected explicitly, and passwords cross IPC once,
 * in the connect config, and are never returned. */

import type {
  Backend,
  DbCell,
  DbPage,
  DbParam,
  DbSchema,
  DbSchemaObject,
  DbSummary,
  DbWriteOutcome,
  PgConfigInput,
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
  kind: "sqlite" | "postgres";
  name: string;
  path: string;
  writable: boolean;
  in_transaction: boolean;
  schema: DbSchemaDto;
}

interface DbWriteOutcomeDto {
  rows_affected: number;
  last_insert_rowid: number | null;
  in_transaction: boolean;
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
    kind: dto.kind,
    name: dto.name,
    path: dto.path,
    writable: dto.writable,
    inTransaction: dto.in_transaction,
    schema: normalizeSchema(dto.schema),
  };
}

type DatabaseBackend = Pick<
  Backend,
  | "dbPickOpen"
  | "dbOpen"
  | "dbOpenWritable"
  | "dbConnectPostgres"
  | "dbExecute"
  | "dbBegin"
  | "dbCommit"
  | "dbRollback"
  | "dbClose"
  | "dbSchema"
  | "dbTablePage"
  | "dbQuery"
>;

export function createDatabaseBackend(invoke: Invoke): DatabaseBackend {
  const backend: DatabaseBackend = {
    async dbPickOpen(writable: boolean): Promise<DbSummary | null> {
      const path = await invoke<string | null>("pick_open_file");
      if (path === null) return null;
      return writable ? backend.dbOpenWritable(path) : backend.dbOpen(path);
    },
    async dbOpen(path: string): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_open", { path }),
      );
    },
    async dbOpenWritable(path: string): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_open_writable", { path }),
      );
    },
    async dbConnectPostgres(config: PgConfigInput): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_connect_postgres", {
          config: {
            host: config.host,
            port: config.port,
            database: config.database,
            user: config.user,
            password: config.password,
            ssl_mode: config.sslMode,
            writable: config.writable,
          },
        }),
      );
    },
    async dbExecute(
      id: number,
      sql: string,
      params: DbParam[],
    ): Promise<DbWriteOutcome> {
      const dto = await invoke<DbWriteOutcomeDto>("db_execute", {
        id,
        sql,
        params,
      });
      return {
        rowsAffected: dto.rows_affected,
        lastInsertRowid: dto.last_insert_rowid,
        inTransaction: dto.in_transaction,
      };
    },
    async dbBegin(id: number): Promise<DbSummary> {
      return normalizeSummary(await invoke<DbSummaryDto>("db_begin", { id }));
    },
    async dbCommit(id: number): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_commit", { id }),
      );
    },
    async dbRollback(id: number): Promise<DbSummary> {
      return normalizeSummary(
        await invoke<DbSummaryDto>("db_rollback", { id }),
      );
    },
    async dbClose(id: number): Promise<void> {
      await invoke("db_close", { id });
    },
    async dbSchema(id: number): Promise<DbSchema> {
      return normalizeSchema(
        await invoke<DbSchemaDto>("db_schema", { id }),
      );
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
