<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { cellIsNull, cellText, pageLabel } from "@/lib/database";
  import { database } from "@/state/database.svelte";

  /* Read-only SQLite browsing: schema on top, one page of
   * rows below, and a query box for a single read-only
   * statement. The backend enforces read-only and paging;
   * this panel only renders what one page carries. */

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
      Open a SQLite database to browse it read-only. The file is
      never modified.
    </p>
    <button
      class="database-open"
      disabled={database.busy}
      onclick={() => void database.openPicked()}
    >
      Open database
    </button>
  {:else}
    <div class="database-head">
      <span class="database-name" title={database.summary.path}>
        {database.summary.name}
      </span>
      <span class="database-readonly">read-only</span>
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
        placeholder="SELECT ... (one read-only statement)"
        aria-label="SQL query"
      ></textarea>
      <button type="submit" disabled={database.busy || sql.trim() === ""}>
        Run
      </button>
    </form>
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
