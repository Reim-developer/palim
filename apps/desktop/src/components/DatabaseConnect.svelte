<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { database } from "@/state/database.svelte";

  /* Explicit PostgreSQL connection form. TLS is required
   * unless the user picks the disable option by name; the
   * password is used for this connection and cleared after
   * the attempt, never stored. */

  let host = $state("localhost");
  let port = $state(5432);
  let databaseName = $state("");
  let user = $state("");
  let password = $state("");
  let sslMode = $state<"require" | "disable">("require");
  let writable = $state(false);

  const ready = $derived(
    host.trim() !== "" &&
      databaseName.trim() !== "" &&
      user.trim() !== "" &&
      port > 0 &&
      port <= 65535,
  );

  async function connect(): Promise<void> {
    await database.connectPostgres({
      host: host.trim(),
      port,
      database: databaseName.trim(),
      user: user.trim(),
      password: password === "" ? null : password,
      sslMode,
      writable,
    });
    password = "";
  }
</script>

<div class="database-connect">
  <div class="tree-section">PostgreSQL</div>
  <label class="git-field">
    Host
    <input
      class="field-input"
      type="text"
      spellcheck="false"
      bind:value={host}
      onkeydown={(event) => event.stopPropagation()}
    />
  </label>
  <label class="git-field">
    Port
    <input
      class="field-input"
      type="number"
      min="1"
      max="65535"
      bind:value={port}
      onkeydown={(event) => event.stopPropagation()}
    />
  </label>
  <label class="git-field">
    Database
    <input
      class="field-input"
      type="text"
      spellcheck="false"
      bind:value={databaseName}
      onkeydown={(event) => event.stopPropagation()}
    />
  </label>
  <label class="git-field">
    User
    <input
      class="field-input"
      type="text"
      spellcheck="false"
      bind:value={user}
      onkeydown={(event) => event.stopPropagation()}
    />
  </label>
  <label class="git-field">
    Password
    <input
      class="field-input"
      type="password"
      bind:value={password}
      onkeydown={(event) => event.stopPropagation()}
    />
  </label>
  <label class="git-field">
    TLS
    <select class="field-input" bind:value={sslMode}>
      <option value="require">Require TLS</option>
      <option value="disable">Disable TLS (plain connection)</option>
    </select>
  </label>
  <label class="git-check">
    <input type="checkbox" bind:checked={writable} />
    Allow writes
  </label>
  <button
    class="database-open"
    disabled={database.busy || !ready}
    onclick={() => void connect()}
  >
    Connect
  </button>
</div>
