<script lang="ts">
  /**
   * @license
   * Copyright 2026 Scheherazade
   * SPDX-License-Identifier: Apache-2.0
   */
  import {
    MAX_SEQUENCE_CHORDS,
    TERMINAL_COMMANDS,
    eventToKeys,
    formatKeys,
  } from "@palim/keybindings";
  import type { BindingScope, CommandId } from "@palim/keybindings";
  import { TERMINAL_LIMITS } from "@palim/settings";
  import type { SettingsScope } from "@palim/settings";
  import { focusEditor } from "@/lib/dom";
  import { editor } from "@/state/editor.svelte";
  import { keyBindings } from "@/state/keybindings.svelte";
  import { settings } from "@/state/settings.svelte";

  /* Settings: two JSONC documents, one panel.
   *
   * The scope selector chooses which document edits land in:
   * User (~/.palim/settings.json) or Workspace
   * (<workspace>/.palim/settings.json, overriding User). Open
   * JSON edits the same document as text, with schema
   * diagnostics; the panel and the JSON stay in sync either
   * way. Binding rows show provenance only when the effective
   * value comes from another layer than the one being edited. */

  interface Capture {
    command: CommandId;
    chords: string[];
  }

  let capture = $state<Capture | null>(null);

  function endCapture(): void {
    capture = null;
    keyBindings.capturing = false;
  }

  function startCapture(command: CommandId): void {
    capture = { command, chords: [] };
    keyBindings.capturing = true;
  }

  $effect(() => {
    if (!capture) return;
    const onKeyDown = (event: KeyboardEvent): void => {
      event.preventDefault();
      event.stopPropagation();
      const current = capture;
      if (!current) return;
      if (event.key === "Escape") {
        endCapture();
        return;
      }
      const chord = eventToKeys(event);
      if (!chord) return; // Lone modifier: keep waiting.
      /* Sequence prefixes are whatever the current bindings
       * use, not a hard-coded leader. Capture continues while
       * the chords so far prefix an existing sequence, up to
       * the three-chord bound dispatch honors, so any command
       * can be rebound to a sequence; the leader itself stays
       * a single chord. */
      const candidate = [...current.chords, chord];
      const candidateKeys = candidate.join(" ");
      const prefixesSequence = keyBindings.bindings.some((entry) =>
        entry.keys.startsWith(`${candidateKeys} `),
      );
      if (
        candidate.length < MAX_SEQUENCE_CHORDS &&
        current.command !== "leader" &&
        prefixesSequence
      ) {
        capture = { command: current.command, chords: candidate };
        return;
      }
      const keys = candidateKeys;
      void keyBindings.setBinding(current.command, keys).then((ok) => {
        if (ok) {
          endCapture();
          focusEditor();
        }
      });
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () =>
      window.removeEventListener("keydown", onKeyDown, { capture: true });
  });

  const groups: { scope: BindingScope; title: string }[] = [
    { scope: "global", title: "Global" },
    { scope: "normal", title: "Normal" },
  ];
  const scopes: { scope: SettingsScope; title: string }[] = [
    { scope: "user", title: "User" },
    { scope: "workspace", title: "Workspace" },
  ];

  function sourceLabel(source: string): string {
    if (source === settings.selectedScope || source === "default") return "";
    return source === "legacy" ? "Legacy" : source[0]?.toUpperCase() + source.slice(1);
  }

  /* The real path the backend resolved for this scope; before
   * the first load there is none to show. */
  const displayPath = $derived(
    settings.loaded
      ? settings.selected.path +
        (settings.selected.exists ? "" : " (not created yet)")
      : settings.error
        ? ""
        : "loading settings",
  );
  /* A Workspace value wins over the User document being edited:
   * the control would write a value that does not take effect. */
  function overridden(source: string): boolean {
    return settings.selectedScope === "user" && source === "workspace";
  }
  /* The shell names a program to execute: only the User scope
   * may set it, so in Workspace scope the control shows the
   * effective value and its provenance, disabled. */
  const shellLocked = $derived(settings.selectedScope === "workspace");
  /* Terminal command bindings are user-only for the same
   * reason as the shell: they start or reveal a session. In
   * Workspace scope the row shows the effective keys and
   * their provenance, disabled. */
  function terminalLocked(command: CommandId): boolean {
    return shellLocked && TERMINAL_COMMANDS.has(command);
  }
  /* The editor diagnostics bar already lists these when the
   * selected document is open; listing them here too would say
   * the same thing twice. */
  const showDiagnostics = $derived(
    editor.stats?.path !== settings.selected.path,
  );

  function openJson(scope: SettingsScope): void {
    void settings.openSettings(scope).then(focusEditor);
  }

  function goToDiagnostic(line: number, column: number): void {
    void settings
      .openSettings(settings.selectedScope)
      .then(() => editor.goTo(line, column))
      .then(focusEditor);
  }
</script>

<div class="settings">
  <div class="settings-scopes" role="tablist" aria-label="Settings scope">
    {#each scopes as entry (entry.scope)}
      <button
        type="button"
        role="tab"
        aria-selected={settings.selectedScope === entry.scope}
        class="settings-scope"
        class:active={settings.selectedScope === entry.scope}
        onclick={() => (settings.selectedScope = entry.scope)}
      >
        {entry.title}
        {#if settings.selectedScope !== entry.scope && settings.stateFor(entry.scope).diagnostics.length > 0}
          <span class="settings-scope-count">
            {settings.stateFor(entry.scope).diagnostics.length}
          </span>
        {/if}
      </button>
    {/each}
  </div>
  <div class="settings-path-row">
    <span class="settings-path" title={settings.selected.path}>
      {displayPath}
    </span>
    <button
      type="button"
      class="text-btn settings-open-json"
      disabled={!settings.loaded}
      onclick={() => openJson(settings.selectedScope)}
    >
      Open JSON
    </button>
  </div>

  {#if settings.error}
    <p class="settings-error">{settings.error}</p>
  {/if}
  {#if settings.selected.recovered}
    <p class="settings-error">Includes recovered unsaved edits.</p>
  {/if}
  {#each showDiagnostics ? settings.selected.diagnostics : [] as diagnostic (diagnostic.start + diagnostic.message)}
    <button
      type="button"
      class="settings-diagnostic"
      class:warning={diagnostic.severity === "warning"}
      onclick={() => goToDiagnostic(diagnostic.line, diagnostic.column)}
    >
      <span class="where">{diagnostic.line + 1}:{diagnostic.column + 1}</span>
      <span>{diagnostic.message}</span>
    </button>
  {/each}

  <div class="settings-section">Editor</div>
  <div class="settings-row">
    <label class="settings-label" for="palim-tab-size">Tab size</label>
    {#if sourceLabel(settings.effective.editorSources.tabSize)}
      <span class="settings-source">
        {sourceLabel(settings.effective.editorSources.tabSize)}
      </span>
    {/if}
    <input
      id="palim-tab-size"
      disabled={!settings.loaded ||
        overridden(settings.effective.editorSources.tabSize)}
      title={overridden(settings.effective.editorSources.tabSize)
        ? "Workspace value wins; edit the Workspace scope to change it"
        : undefined}
      class="settings-number"
      type="number"
      min="1"
      max="16"
      value={settings.effective.editor.tabSize}
      onchange={(event) => {
        const value = Number(event.currentTarget.value);
        if (Number.isInteger(value) && value >= 1 && value <= 16) {
          void settings.setEditorSetting("tabSize", value);
        }
      }}
    />
  </div>
  <div class="settings-row">
    <label class="settings-label" for="palim-insert-spaces">Insert spaces</label>
    {#if sourceLabel(settings.effective.editorSources.insertSpaces)}
      <span class="settings-source">
        {sourceLabel(settings.effective.editorSources.insertSpaces)}
      </span>
    {/if}
    <input
      id="palim-insert-spaces"
      disabled={!settings.loaded ||
        overridden(settings.effective.editorSources.insertSpaces)}
      title={overridden(settings.effective.editorSources.insertSpaces)
        ? "Workspace value wins; edit the Workspace scope to change it"
        : undefined}
      class="settings-checkbox"
      type="checkbox"
      checked={settings.effective.editor.insertSpaces}
      onchange={(event) =>
        void settings.setEditorSetting(
          "insertSpaces",
          event.currentTarget.checked,
        )}
    />
  </div>

  <div class="settings-section">Terminal</div>
  <div class="settings-row">
    <label class="settings-label" for="palim-terminal-shell">Shell</label>
    {#if sourceLabel(settings.effective.terminalSources.shell)}
      <span class="settings-source">
        {sourceLabel(settings.effective.terminalSources.shell)}
      </span>
    {/if}
    <input
      id="palim-terminal-shell"
      disabled={!settings.loaded || shellLocked}
      title={shellLocked
        ? "Shell can only be changed in User settings"
        : "Shell program for new terminals. Empty uses the default shell."}
      class="settings-text"
      type="text"
      placeholder="Default shell"
      value={settings.effective.terminal.shell}
      onchange={(event) => {
        const value = event.currentTarget.value;
        const bytes = new TextEncoder().encode(value).length;
        if (value !== value.trim() || bytes > TERMINAL_LIMITS.maxTextBytes) {
          /* Show the value that is actually in effect, and say
           * why the typed value was not kept. */
          event.currentTarget.value = settings.effective.terminal.shell;
          editor.notify(
            value !== value.trim()
              ? "Shell must not have leading or trailing whitespace"
              : "Shell is too long",
          );
          return;
        }
        void settings.setTerminalSetting("shell", value);
      }}
    />
  </div>
  <div class="settings-row">
    <label class="settings-label" for="palim-terminal-scrollback">
      Scrollback lines
    </label>
    {#if sourceLabel(settings.effective.terminalSources.scrollback)}
      <span class="settings-source">
        {sourceLabel(settings.effective.terminalSources.scrollback)}
      </span>
    {/if}
    <input
      id="palim-terminal-scrollback"
      disabled={!settings.loaded ||
        overridden(settings.effective.terminalSources.scrollback)}
      title={overridden(settings.effective.terminalSources.scrollback)
        ? "Workspace value wins; edit the Workspace scope to change it"
        : undefined}
      class="settings-number"
      type="number"
      min="0"
      max={TERMINAL_LIMITS.maxScrollback}
      value={settings.effective.terminal.scrollback}
      onchange={(event) => {
        const value = Number(event.currentTarget.value);
        if (
          Number.isInteger(value) &&
          value >= 0 &&
          value <= TERMINAL_LIMITS.maxScrollback
        ) {
          void settings.setTerminalSetting("scrollback", value);
        } else {
          /* Never leave an invalid value on screen as if it
           * were in effect. */
          event.currentTarget.value = String(
            settings.effective.terminal.scrollback,
          );
          editor.notify(
            `Scrollback must be an integer from 0 to ${TERMINAL_LIMITS.maxScrollback}`,
          );
        }
      }}
    />
  </div>

  {#each groups as group (group.scope)}
    <div class="settings-group">
      <div class="settings-section">{group.title} key bindings</div>
      {#each keyBindings.bindings.filter((b) => b.scope === group.scope) as binding (binding.command)}
        {@const capturing = capture?.command === binding.command}
        {@const source = sourceLabel(keyBindings.sourceFor(binding.command))}
        <div class="settings-row">
          <span class="settings-label">{binding.label}</span>
          {#if source}<span class="settings-source">{source}</span>{/if}
          <button
            class="settings-keys"
            class:capturing
            disabled={!settings.loaded ||
              terminalLocked(binding.command) ||
              overridden(keyBindings.sourceFor(binding.command))}
            title={terminalLocked(binding.command)
              ? "Terminal keys can only be changed in User settings"
              : overridden(keyBindings.sourceFor(binding.command))
                ? "Workspace binding wins; edit the Workspace scope to change it"
                : "Click, then press the new keys. Esc cancels."}
            onclick={() =>
              capturing ? endCapture() : startCapture(binding.command)}
          >
            {#if capturing}
              {capture && capture.chords.length > 0
                ? `${formatKeys(capture.chords.join(" "))} ...`
                : "Press keys..."}
            {:else}
              <kbd>{formatKeys(binding.keys)}</kbd>
            {/if}
          </button>
          {#if keyBindings.conflicts.has(binding.command)}
            <span class="settings-conflict">
              {keyBindings.conflictText(binding.command)}
            </span>
          {/if}
        </div>
      {/each}
    </div>
  {/each}
  <button
    class="text-btn settings-reset"
    disabled={!settings.loaded}
    onclick={() => {
      endCapture();
      void keyBindings.resetBindings();
    }}
  >
    Reset {settings.selectedScope} bindings
  </button>
</div>
