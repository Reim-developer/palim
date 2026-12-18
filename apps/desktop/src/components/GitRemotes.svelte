<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import type { GitCredentials } from "@palim/editor-core";
  import { git } from "@/state/git.svelte";

  /* Remotes with explicit fetch and push. Credentials are
   * entered per action, used once, and cleared afterward;
   * nothing is stored. Push is never forced. */

  let { root }: { root: string } = $props();

  let remote = $state("");
  let prune = $state(false);
  let setUpstream = $state(false);
  let credentialKind = $state<GitCredentials["kind"]>("none");
  let username = $state("");
  let password = $state("");
  let keyPath = $state("");
  let passphrase = $state("");

  const selectedRemote = $derived(
    git.remotes.some((known) => known.name === remote)
      ? remote
      : (git.remotes[0]?.name ?? ""),
  );

  function credentials(): GitCredentials {
    switch (credentialKind) {
      case "https":
        return { kind: "https", username, password };
      case "ssh_key":
        return {
          kind: "ssh_key",
          username: username === "" ? null : username,
          privateKeyPath: keyPath,
          passphrase: passphrase === "" ? null : passphrase,
        };
      case "ssh_agent":
        return {
          kind: "ssh_agent",
          username: username === "" ? null : username,
        };
      default:
        return { kind: "none" };
    }
  }

  function clearSecrets(): void {
    password = "";
    passphrase = "";
  }

  async function fetchRemote(): Promise<void> {
    await git.fetch(root, selectedRemote, prune, credentials());
    clearSecrets();
  }

  async function pushRemote(): Promise<void> {
    await git.push(
      root,
      selectedRemote,
      git.status?.branch ?? null,
      setUpstream,
      credentials(),
    );
    clearSecrets();
  }
</script>

<div class="tree-section">Remotes</div>
{#each git.remotes as known (known.name)}
  <div class="git-row">
    <span class="git-entry git-branch-row" title={known.url ?? known.name}>
      <span class="git-name">{known.name}</span>
      {#if known.url}
        <span class="git-dir">{known.url}</span>
      {/if}
    </span>
  </div>
{:else}
  <div class="git-note">No remotes configured</div>
{/each}
{#if git.remotes.length > 0}
  <div class="git-form">
    <label class="git-field">
      Remote
      <select class="field-input" bind:value={remote}>
        {#each git.remotes as known (known.name)}
          <option value={known.name}>{known.name}</option>
        {/each}
      </select>
    </label>
    <label class="git-field">
      Credentials
      <select class="field-input" bind:value={credentialKind}>
        <option value="none">None (public or local)</option>
        <option value="https">HTTPS username and password</option>
        <option value="ssh_key">SSH key file</option>
        <option value="ssh_agent">SSH agent</option>
      </select>
    </label>
    {#if credentialKind !== "none"}
      <input
        class="field-input"
        type="text"
        placeholder="Username"
        aria-label="Username"
        spellcheck="false"
        bind:value={username}
        onkeydown={(event) => event.stopPropagation()}
      />
    {/if}
    {#if credentialKind === "https"}
      <input
        class="field-input"
        type="password"
        placeholder="Password or token"
        aria-label="Password or token"
        bind:value={password}
        onkeydown={(event) => event.stopPropagation()}
      />
    {/if}
    {#if credentialKind === "ssh_key"}
      <input
        class="field-input"
        type="text"
        placeholder="Private key path"
        aria-label="Private key path"
        spellcheck="false"
        bind:value={keyPath}
        onkeydown={(event) => event.stopPropagation()}
      />
      <input
        class="field-input"
        type="password"
        placeholder="Key passphrase (optional)"
        aria-label="Key passphrase"
        bind:value={passphrase}
        onkeydown={(event) => event.stopPropagation()}
      />
    {/if}
    <div class="git-form-row">
      <label class="git-check">
        <input type="checkbox" bind:checked={prune} />
        Prune deleted branches
      </label>
      <button
        type="button"
        class="git-commit-btn"
        disabled={git.busy || selectedRemote === ""}
        onclick={() => void fetchRemote()}
      >
        Fetch
      </button>
    </div>
    <div class="git-form-row">
      <label class="git-check">
        <input type="checkbox" bind:checked={setUpstream} />
        Set upstream
      </label>
      <button
        type="button"
        class="git-commit-btn"
        disabled={git.busy || selectedRemote === "" || !git.status?.branch}
        title={git.status?.branch
          ? `Push ${git.status.branch} to ${selectedRemote}`
          : "No branch to push"}
        onclick={() => void pushRemote()}
      >
        Push
      </button>
    </div>
  </div>
{/if}
