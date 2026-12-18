/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import type {
  DbPage,
  DbSummary,
  DbWriteOutcome,
  PgConfigInput,
} from "@palim/editor-core";
import { backend } from "@/lib/backend";
import { DB_PAGE_SIZE } from "@/lib/database";

/* Database session state. The session lives in the desktop
 * backend; read-only is the default and write mode is opened
 * or connected explicitly. This store holds the schema
 * listing and one page of rows at a time. Browsing a table
 * and running a query share the paging controls, and the
 * mode says which one the page belongs to. Where no desktop
 * backend exists the panel says so plainly. */

export type DatabaseMode =
  | { kind: "none" }
  | { kind: "table"; table: string }
  | { kind: "query"; sql: string };

class DatabaseStore {
  summary = $state<DbSummary | null>(null);
  page = $state<DbPage | null>(null);
  mode = $state<DatabaseMode>({ kind: "none" });
  error = $state<string | null>(null);
  notice = $state<string | null>(null);
  busy = $state(false);

  get available(): boolean {
    return backend.kind === "tauri";
  }

  async openPicked(writable: boolean): Promise<void> {
    if (!this.available || this.busy) return;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      const summary = await backend.dbPickOpen(writable);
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

  async connectPostgres(config: PgConfigInput): Promise<boolean> {
    if (!this.available || this.busy) return false;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      this.summary = await backend.dbConnectPostgres(config);
      this.page = null;
      this.mode = { kind: "none" };
      return true;
    } catch (error) {
      this.error = String(error);
      return false;
    } finally {
      this.busy = false;
    }
  }

  /** Executes one write statement in a writable session.
   * Separate from runQuery so a write is never sent by the
   * read path. */
  async executeWrite(sql: string): Promise<void> {
    if (this.summary === null || this.busy) return;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      const outcome: DbWriteOutcome = await backend.dbExecute(
        this.summary.id,
        sql,
        [],
      );
      /* DDL changes the schema listing; refresh it so the
       * panel never shows objects that no longer exist or
       * hides ones just created. */
      const schema = await backend.dbSchema(this.summary.id);
      this.summary = {
        ...this.summary,
        inTransaction: outcome.inTransaction,
        schema,
      };
      this.notice =
        outcome.rowsAffected === 1
          ? "1 row affected"
          : `${outcome.rowsAffected} rows affected`;
      this.page = null;
      this.mode = { kind: "none" };
    } catch (error) {
      this.error = String(error);
    } finally {
      this.busy = false;
    }
  }

  async begin(): Promise<void> {
    await this.#transaction((id) => backend.dbBegin(id), null);
  }

  async commit(): Promise<void> {
    await this.#transaction((id) => backend.dbCommit(id), "Committed");
  }

  async rollback(): Promise<void> {
    await this.#transaction((id) => backend.dbRollback(id), "Rolled back");
  }

  async #transaction(
    action: (id: number) => Promise<DbSummary>,
    notice: string | null,
  ): Promise<void> {
    if (this.summary === null || this.busy) return;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      this.summary = await action(this.summary.id);
      this.notice = notice;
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
    if (this.summary === null || this.busy) return;
    this.busy = true;
    this.error = null;
    try {
      await backend.dbClose(this.summary.id);
      this.summary = null;
      this.page = null;
      this.mode = { kind: "none" };
      this.notice = null;
    } catch (error) {
      /* A failed close is shown, not swallowed: the
       * session may still be open. */
      this.error = String(error);
    } finally {
      this.busy = false;
    }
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
