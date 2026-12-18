/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type { DbPage, DbSummary } from "@palim/editor-core";
import { backend } from "@/lib/backend";
import { DB_PAGE_SIZE } from "@/lib/database";

/* Database viewer state. The database itself lives in the
 * desktop backend, opened read-only; this store holds the
 * schema listing and one page of rows at a time. Browsing a
 * table and running a query share the paging controls, and
 * the mode says which one the page belongs to. Where no
 * desktop backend exists the panel says so plainly. */

export type DatabaseMode =
  | { kind: "none" }
  | { kind: "table"; table: string }
  | { kind: "query"; sql: string };

class DatabaseStore {
  summary = $state<DbSummary | null>(null);
  page = $state<DbPage | null>(null);
  mode = $state<DatabaseMode>({ kind: "none" });
  error = $state<string | null>(null);
  busy = $state(false);

  get available(): boolean {
    return backend.kind === "tauri";
  }

  async openPicked(): Promise<void> {
    if (!this.available || this.busy) return;
    this.busy = true;
    this.error = null;
    try {
      const summary = await backend.dbPickOpen();
      if (summary === null) return;
      this.summary = summary;
      this.page = null;
      this.mode = { kind: "none" };
    } catch (error) {
      this.error = String(error);
    } finally {
      this.busy = false;
    }
  }

  async open(path: string): Promise<void> {
    this.busy = true;
    this.error = null;
    try {
      this.summary = await backend.dbOpen(path);
      this.page = null;
      this.mode = { kind: "none" };
    } catch (error) {
      this.error = String(error);
    } finally {
      this.busy = false;
    }
  }

  async close(): Promise<void> {
    if (this.summary === null) return;
    const id = this.summary.id;
    this.summary = null;
    this.page = null;
    this.mode = { kind: "none" };
    this.error = null;
    await backend.dbClose(id).catch(() => undefined);
  }

  async browse(table: string, offset = 0): Promise<void> {
    if (this.summary === null || this.busy) return;
    this.busy = true;
    this.error = null;
    try {
      this.page = await backend.dbTablePage(
        this.summary.id,
        table,
        offset,
        DB_PAGE_SIZE,
      );
      this.mode = { kind: "table", table };
    } catch (error) {
      this.error = String(error);
    } finally {
      this.busy = false;
    }
  }

  async runQuery(sql: string, offset = 0): Promise<void> {
    if (this.summary === null || this.busy) return;
    this.busy = true;
    this.error = null;
    try {
      this.page = await backend.dbQuery(
        this.summary.id,
        sql,
        [],
        offset,
        DB_PAGE_SIZE,
      );
      this.mode = { kind: "query", sql };
    } catch (error) {
      this.error = String(error);
    } finally {
      this.busy = false;
    }
  }

  async nextPage(): Promise<void> {
    if (this.page === null || !this.page.hasMore) return;
    const offset = this.page.offset + this.page.limit;
    if (this.mode.kind === "table") await this.browse(this.mode.table, offset);
    if (this.mode.kind === "query") await this.runQuery(this.mode.sql, offset);
  }

  async previousPage(): Promise<void> {
    if (this.page === null || this.page.offset === 0) return;
    const offset = Math.max(0, this.page.offset - this.page.limit);
    if (this.mode.kind === "table") await this.browse(this.mode.table, offset);
    if (this.mode.kind === "query") await this.runQuery(this.mode.sql, offset);
  }
}

export const database = new DatabaseStore();
