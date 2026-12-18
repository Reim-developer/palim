/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Database panel shapes. */

export type DbCell =
  | { kind: "null" }
  | { kind: "integer"; value: number }
  | { kind: "real"; value: number }
  | { kind: "text"; value: string; bytes: number; truncated: boolean }
  | { kind: "blob"; previewHex: string; bytes: number; truncated: boolean };

/** A value bound to a query parameter, never interpolated
 * into the statement text. */
export type DbParam =
  | { kind: "null" }
  | { kind: "integer"; value: number }
  | { kind: "real"; value: number }
  | { kind: "text"; value: string };

/** One page of rows; `hasMore` says another page follows,
 * and `truncated` says the backend byte budget cut the page
 * short of its row limit. */
export interface DbPage {
  columns: string[];
  rows: DbCell[][];
  offset: number;
  limit: number;
  hasMore: boolean;
  truncated: boolean;
}

export interface DbSchemaObject {
  kind: string;
  name: string;
  tableName: string;
  sql: string | null;
  sqlTruncated: boolean;
}

export interface DbSchema {
  tables: DbSchemaObject[];
  views: DbSchemaObject[];
  indexes: DbSchemaObject[];
  triggers: DbSchemaObject[];
  truncated: boolean;
}

/** An open database session and its schema listing. The mode
 * is explicit: `writable` is true only when the user opened
 * or connected that way. */
export interface DbSummary {
  id: number;
  kind: "sqlite" | "postgres";
  name: string;
  /** File path, or `user@host/database`. Never a password. */
  path: string;
  writable: boolean;
  inTransaction: boolean;
  schema: DbSchema;
}

/** Explicit PostgreSQL connection config. The password is
 * used for this connection only and never stored. TLS is
 * required unless `sslMode` is explicitly `disable`. */
export interface PgConfigInput {
  host: string;
  port: number;
  database: string;
  user: string;
  password: string | null;
  sslMode: "require" | "disable";
  writable: boolean;
}

/** Outcome of one executed write statement. */
export interface DbWriteOutcome {
  rowsAffected: number;
  lastInsertRowid: number | null;
  inTransaction: boolean;
}

