/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  TERMINAL_DEFAULT_HEIGHT,
  chunkInput,
  clampPanelHeight,
  decodeOutputChunk,
  markExited,
  nextTitle,
  removeTab,
} from "@/lib/terminal";
import type { TerminalTab } from "@/lib/terminal";
import { editor } from "@/state/editor.svelte";
import { settings } from "@/state/settings.svelte";

/* Integrated terminal state.
 *
 * Sessions are real shells owned by the desktop backend; this
 * store holds the tabs, routes output bytes to the view that
 * renders each session, and forwards input and resizes. Where
 * no desktop backend exists the panel says so plainly and no
 * session is ever simulated.
 *
 * Output can arrive before the spawn command returns the
 * session id, so early chunks wait in a bounded buffer keyed by
 * session id and flush when the tab learns its id. */

interface SpawnResult {
  id: number;
  label: string;
  cwd: string;
}

interface OutputPayload {
  id: number;
  data: string;
}

interface ExitPayload {
  id: number;
  code: number | null;
}

/** Early output kept per unknown session, in bytes. The backend
 * queue is the real bound; this only covers the spawn race. */
const MAX_EARLY_OUTPUT_BYTES = 1024 * 1024;

export class TerminalStore {
  open = $state(false);
  height = $state(TERMINAL_DEFAULT_HEIGHT);
  tabs = $state<TerminalTab[]>([]);
  activeKey = $state<number | null>(null);
  /** Bumped when the active terminal should take focus. */
  focusNonce = $state(0);

  #nextKey = 1;
  #handlers = new Map<number, (data: Uint8Array) => void>();
  #earlyOutput = new Map<number, { chunks: Uint8Array[]; bytes: number }>();
  #earlyExit = new Map<number, number | null>();
  #listening = false;

  /** True only where a real shell can start. */
  get available(): boolean {
    return editor.backendKind === "tauri";
  }

  get activeTab(): TerminalTab | null {
    return this.tabs.find((tab) => tab.key === this.activeKey) ?? null;
  }

  /** Shows or hides the panel. Opening with no session starts
   * one, so the toggle always lands on a usable terminal. */
  toggle(): void {
    if (this.open) {
      this.open = false;
      return;
    }
    this.open = true;
    if (this.available && this.tabs.length === 0) {
      this.newTerminal();
    } else {
      this.focusNonce += 1;
    }
  }

  /** Opens the panel and starts another session. */
  newTerminal(): void {
    this.open = true;
    if (!this.available) return;
    const key = this.#nextKey;
    this.#nextKey += 1;
    this.tabs = [
      ...this.tabs,
      {
        key,
        sessionId: null,
        generation: 0,
        title: nextTitle(this.tabs, "Terminal"),
        status: "starting",
        exitCode: null,
        error: "",
      },
    ];
    this.activeKey = key;
    this.focusNonce += 1;
  }

  select(key: number): void {
    if (!this.tabs.some((tab) => tab.key === key)) return;
    this.activeKey = key;
    this.focusNonce += 1;
  }

  /** Closes a tab and its session. Closing the last tab leaves
   * the panel open on its empty state. */
  async closeTab(key: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab) return;
    const removed = removeTab(this.tabs, key, this.activeKey);
    this.tabs = removed.tabs;
    this.activeKey = removed.activeKey;
    this.#handlers.delete(key);
    if (tab.sessionId !== null) {
      try {
        await invoke("terminal_close", { id: tab.sessionId });
      } catch {
        /* Already closed in the backend; the tab is gone. */
      }
    }
    if (this.activeKey !== null) this.focusNonce += 1;
  }

  /** Restarts an exited or failed tab in place. */
  async restart(key: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || !this.available) return;
    if (tab.sessionId !== null) {
      try {
        await invoke("terminal_close", { id: tab.sessionId });
      } catch {
        /* Already closed in the backend. */
      }
    }
    this.tabs = this.tabs.map((entry) =>
      entry.key === key
        ? {
            ...entry,
            sessionId: null,
            generation: entry.generation + 1,
            status: "starting" as const,
            exitCode: null,
            error: "",
          }
        : entry,
    );
    this.activeKey = key;
    this.open = true;
    this.focusNonce += 1;
  }

  setHeight(height: number): void {
    this.height = clampPanelHeight(height, window.innerHeight);
  }

  /** Registers the output sink for one tab view. Returns an
   * unregister function for view teardown. */
  registerHandler(
    key: number,
    handler: (data: Uint8Array) => void,
  ): () => void {
    this.#handlers.set(key, handler);
    return () => {
      if (this.#handlers.get(key) === handler) this.#handlers.delete(key);
    };
  }

  /** Starts the shell for a tab at the measured size. Called by
   * the view once the emulator is fitted, so the shell prompt
   * is drawn at the real width from the first byte. */
  async start(key: number, cols: number, rows: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || tab.sessionId !== null || tab.status !== "starting") return;
    if (!this.available) return;
    this.#ensureListening();
    const terminal = settings.effective.terminal;
    const cwd =
      editor.workspacePath && editor.workspacePath.length > 0
        ? editor.workspacePath
        : null;
    try {
      const result = await invoke<SpawnResult>("terminal_spawn", {
        shell: terminal.shell.length > 0 ? terminal.shell : null,
        args: [...terminal.args],
        cwd,
        cols,
        rows,
      });
      const current = this.tabs.find((entry) => entry.key === key);
      if (!current) {
        /* Tab closed while the shell started: close the session
         * so no shell outlives its tab. */
        await invoke("terminal_close", { id: result.id }).catch(() => undefined);
        return;
      }
      this.tabs = this.tabs.map((entry) =>
        entry.key === key
          ? {
              ...entry,
              sessionId: result.id,
              title: nextTitle(
                this.tabs.filter((other) => other.key !== key),
                result.label,
              ),
              status: "running" as const,
            }
          : entry,
      );
      this.#flushEarly(key, result.id);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      this.tabs = this.tabs.map((entry) =>
        entry.key === key
          ? { ...entry, status: "error" as const, error: message }
          : entry,
      );
    }
  }

  /** Forwards user input, chunking large pastes under the
   * backend bound. Input for an exited session is dropped:
   * the exit state is already on screen. */
  async write(key: number, data: string): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || tab.sessionId === null || tab.status === "exited") return;
    const sessionId = tab.sessionId;
    for (const chunk of chunkInput(data)) {
      try {
        await invoke("terminal_write", { id: sessionId, data: chunk });
      } catch {
        return;
      }
    }
  }

  async resize(key: number, cols: number, rows: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || tab.sessionId === null) return;
    try {
      await invoke("terminal_resize", { id: tab.sessionId, cols, rows });
    } catch {
      /* A resize racing exit or close needs no message. */
    }
  }

  #ensureListening(): void {
    if (this.#listening || !this.available) return;
    this.#listening = true;
    void listen<OutputPayload>("palim://terminal-output", (event) => {
      this.#onOutput(event.payload.id, decodeOutputChunk(event.payload.data));
    });
    void listen<ExitPayload>("palim://terminal-exit", (event) => {
      this.#onExit(event.payload.id, event.payload.code);
    });
  }

  #onOutput(sessionId: number, data: Uint8Array): void {
    const tab = this.tabs.find((entry) => entry.sessionId === sessionId);
    if (!tab) {
      /* Bound the map itself: output for a closed session is
       * dropped once too many unknown sessions are buffered. */
      if (
        !this.#earlyOutput.has(sessionId) &&
        this.#earlyOutput.size >= 16
      ) {
        const oldest = this.#earlyOutput.keys().next().value;
        if (oldest !== undefined) this.#earlyOutput.delete(oldest);
      }
      const early = this.#earlyOutput.get(sessionId) ?? { chunks: [], bytes: 0 };
      if (early.bytes + data.length <= MAX_EARLY_OUTPUT_BYTES) {
        early.chunks.push(data);
        early.bytes += data.length;
        this.#earlyOutput.set(sessionId, early);
      }
      return;
    }
    this.#handlers.get(tab.key)?.(data);
  }

  #onExit(sessionId: number, code: number | null): void {
    if (!this.tabs.some((entry) => entry.sessionId === sessionId)) {
      if (this.#earlyExit.size >= 16) this.#earlyExit.clear();
      this.#earlyExit.set(sessionId, code);
      return;
    }
    this.tabs = markExited(this.tabs, sessionId, code);
  }

  #flushEarly(key: number, sessionId: number): void {
    const early = this.#earlyOutput.get(sessionId);
    if (early) {
      this.#earlyOutput.delete(sessionId);
      const handler = this.#handlers.get(key);
      for (const chunk of early.chunks) handler?.(chunk);
    }
    if (this.#earlyExit.has(sessionId)) {
      const code = this.#earlyExit.get(sessionId) ?? null;
      this.#earlyExit.delete(sessionId);
      this.tabs = markExited(this.tabs, sessionId, code);
    }
  }
}

export const terminal = new TerminalStore();
