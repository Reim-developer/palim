<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import { untrack } from "svelte";
  import { pluginValueText } from "@/lib/plugins";
  import { editor } from "@/state/editor.svelte";
  import { plugins } from "@/state/plugins.svelte";

  /* Plugin management: inspect a folder's manifest, grant
   * capabilities explicitly (none by default), install,
   * enable, disable, uninstall, and call exports. Grants
   * and installations live only for this session. */

  let directory = $state("");
  let callFunction = $state<Record<number, string>>({});
  let callText = $state<Record<number, string>>({});
  let callArgs = $state<Record<number, string>>({});
  let confirmingUninstall = $state<number | null>(null);

  $effect(() => {
    const visible = editor.leftOpen && editor.panel === "plugins";
    if (visible) untrack(() => void plugins.refresh());
  });

  const capabilityText: Record<string, string> = {
    log: "write messages to the plugin log",
    clock: "read elapsed time since the plugin loaded",
  };

  async function pick(): Promise<void> {
    const path = await plugins.pickDirectory();
    if (path !== null) directory = path;
  }
</script>

<div class="review-panel">
  {#if !plugins.available}
    <p class="panel-note">Plugins need the desktop application.</p>
  {:else}
    {#if plugins.error !== null}
      <p class="database-error" role="alert">{plugins.error}</p>
    {:else if plugins.notice !== null}
      <p class="database-notice" role="status">{plugins.notice}</p>
    {/if}

    <div class="tree-section">Install from folder</div>
    <div class="git-form">
      <div class="git-form-row">
        <input
          class="field-input"
          type="text"
          placeholder="Plugin folder path"
          aria-label="Plugin folder path"
          spellcheck="false"
          bind:value={directory}
          onkeydown={(event) => event.stopPropagation()}
        />
        <button type="button" class="git-commit-btn" onclick={() => void pick()}>
          Pick
        </button>
      </div>
      <button
        type="button"
        class="git-commit-btn"
        disabled={plugins.busy || directory === ""}
        onclick={() => void plugins.inspect(directory)}
      >
        Inspect manifest
      </button>
    </div>

    {#if plugins.inspected !== null}
      {@const info = plugins.inspected.info}
      <div class="review-card">
        <div class="review-card-head">
          <span>{info.name} {info.version}</span>
        </div>
        {#if info.capabilities.length === 0}
          <p class="panel-note">Requests no capabilities.</p>
        {:else}
          <p class="panel-note">
            This plugin loads only with every capability it
            requests. Grant all of them, or do not install it:
          </p>
          {#each info.capabilities as capability (capability)}
            <label class="git-check">
              <input
                type="checkbox"
                checked={plugins.grants.includes(capability)}
                onchange={(event) =>
                  plugins.toggleGrant(capability, event.currentTarget.checked)}
              />
              {capability}: {capabilityText[capability] ?? capability}
            </label>
          {/each}
        {/if}
        <button
          type="button"
          class="git-commit-btn"
          disabled={plugins.busy || !plugins.grantsComplete}
          onclick={() => void plugins.install()}
        >
          Install and load
        </button>
      </div>
    {/if}

    <div class="tree-section">Installed</div>
    {#each plugins.installed as plugin (plugin.id)}
      <div class="review-card">
        <div class="review-card-head">
          <span>{plugin.name} {plugin.version}</span>
          <span class="database-readonly">
            {plugin.enabled ? "enabled" : "disabled"}
          </span>
        </div>
        <p class="panel-note" title={plugin.directory}>{plugin.directory}</p>
        <p class="panel-note">
          Granted: {plugin.granted.length === 0
            ? "none"
            : plugin.granted.join(", ")}
        </p>
        {#if plugin.exports.length === 0}
          <p class="panel-note">No callable functions.</p>
        {/if}
        <div class="git-form-row">
          {#if plugin.enabled}
            <button
              type="button"
              class="git-commit-btn"
              disabled={plugins.busy}
              onclick={() => void plugins.disable(plugin.id)}
            >
              Disable
            </button>
          {:else}
            <button
              type="button"
              class="git-commit-btn"
              disabled={plugins.busy}
              onclick={() => void plugins.enable(plugin.id)}
            >
              Enable
            </button>
          {/if}
          {#if confirmingUninstall === plugin.id}
            <button
              type="button"
              class="git-commit-btn danger"
              disabled={plugins.busy}
              onclick={() => {
                confirmingUninstall = null;
                void plugins.uninstall(plugin.id);
              }}
            >
              Uninstall
            </button>
            <button
              type="button"
              class="git-commit-btn"
              onclick={() => (confirmingUninstall = null)}
            >
              Keep
            </button>
          {:else}
            <button
              type="button"
              class="git-commit-btn"
              disabled={plugins.busy}
              onclick={() => (confirmingUninstall = plugin.id)}
            >
              Uninstall
            </button>
          {/if}
        </div>

        {#if plugin.enabled && plugin.exports.length > 0}
          <div class="git-form">
            <label class="git-field">
              Function
              <select
                class="field-input"
                value={callFunction[plugin.id] ?? plugin.exports[0]}
                onchange={(event) =>
                  (callFunction[plugin.id] = event.currentTarget.value)}
              >
                {#each plugin.exports as name (name)}
                  <option value={name}>
                    {name}{plugin.textExports.includes(name) ? " (text)" : ""}
                  </option>
                {/each}
              </select>
            </label>
            {#if plugin.textExports.includes(
              callFunction[plugin.id] ?? plugin.exports[0] ?? "",
            )}
              <textarea
                class="field-input review-custom"
                rows="3"
                placeholder="Text to send"
                aria-label="Text to send to {plugin.name}"
                value={callText[plugin.id] ?? ""}
                oninput={(event) =>
                  (callText[plugin.id] = event.currentTarget.value)}
                onkeydown={(event) => event.stopPropagation()}
              ></textarea>
              <button
                type="button"
                class="git-commit-btn"
                disabled={plugins.busy}
                onclick={() =>
                  void plugins.callText(
                    plugin.id,
                    callFunction[plugin.id] ?? plugin.exports[0] ?? "",
                    callText[plugin.id] ?? "",
                  )}
              >
                Call with text
              </button>
            {:else}
              <input
                class="field-input"
                type="text"
                placeholder="Arguments as JSON, e.g. [1, 2.5]"
                aria-label="Scalar arguments for {plugin.name}"
                spellcheck="false"
                value={callArgs[plugin.id] ?? ""}
                oninput={(event) =>
                  (callArgs[plugin.id] = event.currentTarget.value)}
                onkeydown={(event) => event.stopPropagation()}
              />
              <button
                type="button"
                class="git-commit-btn"
                disabled={plugins.busy}
                onclick={() =>
                  void plugins.callScalar(
                    plugin.id,
                    callFunction[plugin.id] ?? plugin.exports[0] ?? "",
                    callArgs[plugin.id] ?? "",
                  )}
              >
                Call
              </button>
            {/if}
          </div>
        {/if}

        {#if plugins.lastCall?.pluginId === plugin.id}
          {@const result = plugins.lastCall.result}
          <div class="review-edit">
            {#if "text" in result}
              <pre class="review-side">{result.text === ""
                  ? "(empty)"
                  : result.text}</pre>
            {:else}
              <pre class="review-side">{result.values
                  .map(pluginValueText)
                  .join(", ") || "(no values)"}</pre>
            {/if}
            {#each result.log as line, index (index)}
              <p class="panel-note">{line}</p>
            {/each}
            {#if result.droppedLogMessages > 0}
              <p class="panel-note">
                {result.droppedLogMessages} log message{result.droppedLogMessages ===
                1
                  ? ""
                  : "s"} dropped at the limit
              </p>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      <p class="panel-note">No plugins installed.</p>
    {/each}
  {/if}
</div>
