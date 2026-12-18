<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import DatabaseConnect from "@/components/DatabaseConnect.svelte";
  import { cellIsNull, cellText, modeLabel, pageLabel } from "@/lib/database";
  import { database } from "@/state/database.svelte";

  /* Database sessions: SQLite files and PostgreSQL
   * connections, read-only unless opened writable by name.
   * Schema on top, one page of rows below, a query box for
   * one read-only statement, and -- in a writable session --
   * a separate explicit write action with transaction
   * controls. The backend enforces mode and paging; this
   * panel only renders what one page carries. */

  let sql = $state("");

  const objects = $derived(
    database.summary === null
      ? []
      : [
          ...database.summary.schema.tables.map((object) => ({
            ...object,
            label: "table",
          })),
          ...database.summary.schema.views.map((object) => ({
            ...object,
            label: "view",
          })),
        ],
  );
</script>

<div class="database-panel">
  {#if !database.available}
    <p class="panel-note">
      Database browsing needs the desktop application.
    </p>
  {:else if database.summary === null}
    <p class="panel-note">
      Open a SQLite database read-only, or writable when you
      mean to change it.
    </p>
    <div class="git-form-row">
      <button
        class="database-open"
        disabled={database.busy}
        onclick={() => void database.openPicked(false)}
      >
        Open read-only
      </button>
      <button
        class="database-open"
        disabled={database.busy}
        onclick={() => void database.openPicked(true)}
      >
        Open writable
      </button>
    </div>
    <DatabaseConnect />
  {:else}
    <div class="database-head">
      <span class="database-name" title={database.summary.path}>
        {database.summary.name}
      </span>
      <span class="database-readonly">{modeLabel(database.summary)}</span>
      <button
        class="database-close"
        onclick={() => void database.close()}
      >
        Close
      </button>
    </div>

    <div class="database-objects">
      {#each objects as object (object.label + object.name)}
        <button
          class="database-object"
          class:active={database.mode.kind === "table" &&
            database.mode.table === object.name}
          title={object.sql ?? object.name}
          onclick={() => void database.browse(object.name)}
        >
          <span class="database-object-name">{object.name}</span>
          <span class="database-object-kind">{object.label}</span>
        </button>
      {:else}
        <p class="panel-note">No tables or views.</p>
      {/each}
      {#if database.summary.schema.truncated}
        <p class="panel-note">Schema listing truncated.</p>
      {/if}
    </div>

    <form
      class="database-query"
      onsubmit={(event) => {
        event.preventDefault();
        void database.runQuery(sql);
      }}
    >
      <textarea
        class="field-input database-sql"
        bind:value={sql}
        rows="3"
        placeholder="One statement"
        aria-label="SQL query"
      ></textarea>
      <div class="git-form-row">
        <button type="submit" disabled={database.busy || sql.trim() === ""}>
          Run query
        </button>
        {#if database.summary.writable}
          <button
            type="button"
            disabled={database.busy || sql.trim() === ""}
            title="Execute as one write statement"
            onclick={() => void database.executeWrite(sql)}
          >
            Execute write
          </button>
        {/if}
      </div>
    </form>
    {#if database.summary.writable}
      <div class="git-form-row">
        {#if database.summary.inTransaction}
          <button
            class="database-open"
            disabled={database.busy}
            onclick={() => void database.commit()}
          >
            Commit
          </button>
          <button
            class="database-open"
            disabled={database.busy}
            onclick={() => void database.rollback()}
          >
            Roll back
          </button>
        {:else}
          <button
            class="database-open"
            disabled={database.busy}
            onclick={() => void database.begin()}
          >
            Begin transaction
          </button>
        {/if}
      </div>
    {/if}
    {#if database.notice !== null}
      <p class="database-notice" role="status">{database.notice}</p>
    {/if}
  {/if}

  {#if database.error !== null}
    <p class="database-error" role="alert">{database.error}</p>
  {/if}

  {#if database.page !== null}
    <div class="database-pager">
      <button
        disabled={database.busy || database.page.offset === 0}
        onclick={() => void database.previousPage()}
      >
        Previous
      </button>
      <span>{pageLabel(database.page)}</span>
      <button
        disabled={database.busy || !database.page.hasMore}
        onclick={() => void database.nextPage()}
      >
        Next
      </button>
    </div>
    <div class="database-grid-wrap">
      <table class="database-grid">
        <thead>
          <tr>
            {#each database.page.columns as column, index (index)}
              <th>{column}</th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each database.page.rows as row, rowIndex (rowIndex)}
            <tr>
              {#each row as cell, cellIndex (cellIndex)}
                <td class:null={cellIsNull(cell)} title={cellText(cell)}>
                  {cellText(cell)}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>
