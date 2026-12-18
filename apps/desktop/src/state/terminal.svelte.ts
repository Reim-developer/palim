/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  EarlyOutputBuffer,
  MAX_QUEUED_INPUT_CHARS,
  MAX_TERMINAL_TABS,
  TERMINAL_DEFAULT_HEIGHT,
  chunkInput,
  clampPanelHeight,
  decodeOutputChunk,
  markExited,
  nextTitle,
  removeTab,
} from "@/lib/terminal";
import type { TerminalTab } from "@/lib/terminal";
import { focusEditor } from "@/lib/dom";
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
 * Output is flow-controlled end to end: the backend sends a
 * bounded window of chunks, the view acknowledges each chunk
 * after the emulator processes it, and only then does the
 * window advance. Output that arrives before the spawn command
 * returns the session id waits in a bounded, expiring buffer;
 * output that overflows that buffer, or expires there, is
 * recorded by its highest sequence and acknowledged when the
 * tab appears, so delivery stalls only until then instead of
 * dropping the whole stream or stalling forever, and the tab
 * reports the loss once. Closed session ids are remembered
 * briefly so late output for them is acknowledged and dropped
 * instead of filling the early buffer against starting tabs.
 * Input typed while a shell starts is queued in order behind
 * the size resync; input to a program that is not reading
 * retries against the bounded backend queue without blocking
 * the interface, and closing the tab cancels it. */

interface SpawnResult {
  id: number;
  label: string;
  cwd: string;
}

interface OutputPayload {
  id: number;
  seq: number;
  data: string;
}

interface ExitPayload {
  id: number;
  code: number | null;
  signal: string | null;
}

type OutputHandler = (data: Uint8Array, done: () => void) => void;

interface PendingOutput {
  sessionId: number;
  seq: number;
  data: Uint8Array;
}

/** Per-tab runtime that is not rendered: queues and identity
 * for one generation of one tab. */
interface Runtime {
  generation: number;
  sessionId: number | null;
  starting: boolean;
  cancelled: boolean;
  inputChain: Promise<void>;
  queuedInputChars: number;
  pendingResize: { cols: number; rows: number } | null;
  pendingOutput: PendingOutput[];
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

export class TerminalStore {
  open = $state(false);
  height = $state(TERMINAL_DEFAULT_HEIGHT);
  tabs = $state<TerminalTab[]>([]);
  activeKey = $state<number | null>(null);
  /** Bumped when the active terminal should take focus. */
  focusNonce = $state(0);

  #nextKey = 1;
  #handlers = new Map<
    number,
    { generation: number; handler: OutputHandler }
  >();
  #runtime = new Map<number, Runtime>();
  #early = new EarlyOutputBuffer();
  /** Recently closed session ids, bounded: late events for
   * them are dropped, never buffered as early output. */
  #discarded = new Set<number>();
  #listenPromise: Promise<boolean> | null = null;
  #starting = new Set<string>();
  #restarting = new Set<number>();

  /** True only where a real shell can start. */
  get available(): boolean {
    return editor.backendKind === "tauri";
  }

  get activeTab(): TerminalTab | null {
    return this.tabs.find((tab) => tab.key === this.activeKey) ?? null;
  }

  /** Shows or hides the panel. Opening with no session starts
   * one, so the toggle always lands on a usable terminal.
   * Closing returns focus to the editor when focus was inside
   * the panel. */
  toggle(): void {
    if (this.open) {
      const focusInside = this.#focusInsidePanel();
      this.open = false;
      if (focusInside) focusEditor();
      return;
    }
    this.open = true;
    this.reclampHeight();
    if (this.available && this.tabs.length === 0) {
      this.newTerminal();
    } else {
      this.focusNonce += 1;
    }
  }

  /** Opens the panel and starts another session. At the cap
   * the refusal is plain and no tab is created. */
  newTerminal(): boolean {
    this.open = true;
    this.reclampHeight();
    if (!this.available) return false;
    if (this.tabs.length >= MAX_TERMINAL_TABS) {
      editor.notify(
        `At most ${MAX_TERMINAL_TABS} terminals can be open. Close one first.`,
      );
      return false;
    }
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
        exitSignal: null,
        error: "",
      },
    ];
    this.activeKey = key;
    this.focusNonce += 1;
    return true;
  }

  select(key: number, focusTerminal = true): void {
    if (!this.tabs.some((tab) => tab.key === key)) return;
    this.activeKey = key;
    if (focusTerminal) this.focusNonce += 1;
  }

  /** Closes a tab and its session, terminating the process
   * tree in the backend. Closing the last tab leaves the
   * panel open on its empty state and returns focus to the
   * editor; otherwise the neighboring tab takes focus when
   * the closed tab had it. */
  async closeTab(key: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab) return;
    const wasActive = this.activeKey === key;
    const focusInside = this.#focusInsidePanel();
    const runtime = this.#runtime.get(key);
    if (runtime) runtime.cancelled = true;
    this.#runtime.delete(key);
    this.#handlers.delete(key);
    if (tab.sessionId !== null) this.#discardSession(tab.sessionId);
    const removed = removeTab(this.tabs, key, this.activeKey);
    this.tabs = removed.tabs;
    this.activeKey = removed.activeKey;
    if (tab.sessionId !== null) {
      try {
        await invoke("terminal_close", { id: tab.sessionId });
      } catch {
        /* Already closed in the backend; the tab is gone. */
      }
    }
    if (this.activeKey !== null && (wasActive || focusInside)) {
      this.focusNonce += 1;
    } else if (this.activeKey === null && focusInside) {
      focusEditor();
    }
  }

  /** Restarts an exited or failed tab in place. A second
   * restart while one is in progress, and a close during the
   * restart, are both defined: the tab is never resurrected
   * and never restarted twice. */
  async restart(key: number): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || !this.available || this.#restarting.has(key)) return;
    if (tab.status !== "exited" && tab.status !== "error") return;
    this.#restarting.add(key);
    try {
      const generation = tab.generation;
      const runtime = this.#runtime.get(key);
      if (runtime) runtime.cancelled = true;
      if (tab.sessionId !== null) {
        this.#discardSession(tab.sessionId);
        try {
          await invoke("terminal_close", { id: tab.sessionId });
        } catch {
          /* Already closed in the backend. */
        }
      }
      const current = this.tabs.find((entry) => entry.key === key);
      if (!current || current.generation !== generation) return;
      this.#runtime.delete(key);
      this.#handlers.delete(key);
      this.tabs = this.tabs.map((entry) =>
        entry.key === key
          ? {
              ...entry,
              sessionId: null,
              generation: entry.generation + 1,
              status: "starting" as const,
              exitCode: null,
              exitSignal: null,
              error: "",
            }
          : entry,
      );
      this.activeKey = key;
      this.open = true;
      this.focusNonce += 1;
    } finally {
      this.#restarting.delete(key);
    }
  }

  setHeight(height: number): void {
    this.height = clampPanelHeight(height, window.innerHeight);
  }

  /** Reclamps the panel height to the current viewport, so a
   * window resize never leaves the panel covering the editor. */
  reclampHeight(): void {
    if (typeof window === "undefined") return;
    this.height = clampPanelHeight(this.height, window.innerHeight);
  }

  /** Registers the output sink for one tab view generation.
   * The sink acknowledges each chunk through its callback
   * after the emulator processes it. Returns an unregister
   * function for view teardown. */
  registerHandler(
    key: number,
    generation: number,
    handler: OutputHandler,
  ): () => void {
    this.#handlers.set(key, { generation, handler });
    this.#pumpOutput(key);
    return () => {
      if (this.#handlers.get(key)?.handler === handler) {
        this.#handlers.delete(key);
      }
    };
  }

  /** Starts the shell for a tab at the measured size. Called by
   * the view once the emulator is fitted, so the shell prompt
   * is drawn at the real width from the first byte. The event
   * listeners are awaited before spawning, so no output can
   * arrive before there is somewhere for it to go. */
  async start(
    key: number,
    generation: number,
    cols: number,
    rows: number,
  ): Promise<void> {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (
      !tab ||
      tab.generation !== generation ||
      tab.sessionId !== null ||
      tab.status !== "starting" ||
      !this.available
    ) {
      return;
    }
    const startId = `${key}:${generation}`;
    if (this.#starting.has(startId)) return;
    this.#starting.add(startId);
    const runtime = this.#runtimeFor(key, generation);
    runtime.starting = true;
    try {
      if (!(await this.#ensureListening())) {
        this.#failStart(key, generation, "Terminal could not be started");
        return;
      }
      if (!this.#isCurrent(key, generation)) return;
      const terminal = settings.effective.terminal;
      const cwd =
        editor.workspacePath && editor.workspacePath.length > 0
          ? editor.workspacePath
          : null;
      let result: SpawnResult;
      try {
        result = await invoke<SpawnResult>("terminal_spawn", {
          shell: terminal.shell.length > 0 ? terminal.shell : null,
          args: [...terminal.args],
          cwd,
          cols,
          rows,
        });
      } catch (error) {
        const message = error instanceof Error ? error.message : String(error);
        this.#failStart(key, generation, message);
        return;
      }
      if (!this.#isCurrent(key, generation)) {
        /* Tab closed or restarted while the shell started:
         * close the session so no shell outlives its tab. */
        this.#discardSession(result.id);
        await invoke("terminal_close", { id: result.id }).catch(
          () => undefined,
        );
        return;
      }
      runtime.sessionId = result.id;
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
      const early = this.#early.claim(result.id);
      for (const chunk of early.chunks) {
        runtime.pendingOutput.push({
          sessionId: result.id,
          seq: chunk.seq,
          data: chunk.data,
        });
      }
      if (early.acknowledgeThrough !== null) {
        /* Dropped or expired early output is acknowledged
         * now that the tab exists: this is what unstalls the
         * backend window, including when every early chunk
         * was dropped and nothing was kept to acknowledge. */
        this.#acknowledge(result.id, early.acknowledgeThrough);
      }
      if (early.overflowed) {
        editor.notify(
          "Some early terminal output could not be kept and was dropped",
        );
      }
      this.#pumpOutput(key);
      if (early.exit) {
        this.tabs = markExited(
          this.tabs,
          result.id,
          early.exit.code,
          early.exit.signal,
        );
      }
      /* Size resync: a resize that arrived while spawning is
       * applied before queued input is released. */
      let applied = { cols, rows };
      while (
        runtime.pendingResize &&
        (runtime.pendingResize.cols !== applied.cols ||
          runtime.pendingResize.rows !== applied.rows) &&
        this.#isCurrent(key, generation)
      ) {
        applied = runtime.pendingResize;
        runtime.pendingResize = null;
        await invoke("terminal_resize", {
          id: result.id,
          cols: applied.cols,
          rows: applied.rows,
        }).catch(() => undefined);
      }
    } finally {
      runtime.starting = false;
      this.#starting.delete(startId);
    }
  }

  /** Queues user input in order, chunking large pastes under
   * the backend bound. Input typed while the shell starts
   * waits behind the size resync; input to a program that is
   * not reading retries against the bounded backend queue.
   * Input for an exited session is dropped: the exit state is
   * already on screen. */
  write(key: number, generation: number, data: string): void {
    if (data.length === 0) return;
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || tab.generation !== generation) return;
    if (tab.status === "exited" || tab.status === "error") return;
    const runtime = this.#runtimeFor(key, generation);
    if (runtime.cancelled) return;
    if (runtime.queuedInputChars + data.length > MAX_QUEUED_INPUT_CHARS) {
      editor.notify("Paste stopped: too much input is already queued");
      return;
    }
    runtime.queuedInputChars += data.length;
    runtime.inputChain = runtime.inputChain.then(async () => {
      try {
        await this.#writeAll(key, generation, runtime, data);
      } finally {
        runtime.queuedInputChars -= data.length;
      }
    });
  }

  /** Resizes a session. A resize during spawn is recorded and
   * applied by the size resync; afterwards it goes straight
   * to the backend, never queued behind input. */
  resize(key: number, generation: number, cols: number, rows: number): void {
    const tab = this.tabs.find((entry) => entry.key === key);
    if (!tab || tab.generation !== generation) return;
    const runtime = this.#runtimeFor(key, generation);
    runtime.pendingResize = { cols, rows };
    if (runtime.starting || runtime.sessionId === null) return;
    const sessionId = runtime.sessionId;
    runtime.pendingResize = null;
    void invoke("terminal_resize", { id: sessionId, cols, rows }).catch(
      () => undefined,
    );
  }

  async #writeAll(
    key: number,
    generation: number,
    runtime: Runtime,
    data: string,
  ): Promise<void> {
    while (
      !runtime.cancelled &&
      this.#isCurrent(key, generation) &&
      (runtime.starting || runtime.sessionId === null)
    ) {
      const tab = this.tabs.find((entry) => entry.key === key);
      if (!tab || tab.status === "exited" || tab.status === "error") return;
      await sleep(10);
    }
    if (runtime.cancelled || runtime.sessionId === null) return;
    const sessionId = runtime.sessionId;
    for (const chunk of chunkInput(data)) {
      for (;;) {
        if (runtime.cancelled || !this.#isCurrent(key, generation)) return;
        const tab = this.tabs.find((entry) => entry.key === key);
        if (!tab || tab.status === "exited" || tab.status === "error") return;
        try {
          await invoke("terminal_write", { id: sessionId, data: chunk });
          break;
        } catch (error) {
          const message =
            error instanceof Error ? error.message : String(error);
          if (message.includes("queue is full")) {
            /* The program is not reading. The interface stays
             * responsive; closing the tab cancels the retry. */
            await sleep(50);
            continue;
          }
          if (message.includes("has exited")) return;
          editor.notify("Could not write to the terminal");
          return;
        }
      }
    }
  }

  #runtimeFor(key: number, generation: number): Runtime {
    const existing = this.#runtime.get(key);
    if (existing && existing.generation === generation) return existing;
    if (existing) existing.cancelled = true;
    const runtime: Runtime = {
      generation,
      sessionId: null,
      starting: false,
      cancelled: false,
      inputChain: Promise.resolve(),
      queuedInputChars: 0,
      pendingResize: null,
      pendingOutput: [],
    };
    this.#runtime.set(key, runtime);
    return runtime;
  }

  #isCurrent(key: number, generation: number): boolean {
    const tab = this.tabs.find((entry) => entry.key === key);
    return tab !== undefined && tab.generation === generation;
  }

  #failStart(key: number, generation: number, message: string): void {
    if (!this.#isCurrent(key, generation)) return;
    this.tabs = this.tabs.map((entry) =>
      entry.key === key && entry.generation === generation
        ? { ...entry, status: "error" as const, error: message }
        : entry,
    );
  }

  #focusInsidePanel(): boolean {
    return (
      typeof document !== "undefined" &&
      document.activeElement instanceof HTMLElement &&
      document.activeElement.closest(".terminal-panel") !== null
    );
  }

  /** Registers both event listeners once, awaited by spawn.
   * A failure resets the cached promise so the next start
   * retries instead of failing forever. */
  #ensureListening(): Promise<boolean> {
    if (this.#listenPromise) return this.#listenPromise;
    if (!this.available) return Promise.resolve(false);
    this.#listenPromise = (async (): Promise<boolean> => {
      let unlistenOutput: UnlistenFn | null = null;
      try {
        unlistenOutput = await listen<OutputPayload>(
          "palim://terminal-output",
          (event) => {
            this.#onOutput(
              event.payload.id,
              event.payload.seq,
              decodeOutputChunk(event.payload.data),
            );
          },
        );
        await listen<ExitPayload>("palim://terminal-exit", (event) => {
          this.#onExit(
            event.payload.id,
            event.payload.code,
            event.payload.signal,
          );
        });
        return true;
      } catch {
        unlistenOutput?.();
        this.#listenPromise = null;
        return false;
      }
    })();
    return this.#listenPromise;
  }

  #onOutput(sessionId: number, seq: number, data: Uint8Array): void {
    if (this.#discarded.has(sessionId)) {
      /* A closed session's late output is acknowledged and
       * dropped, never buffered against starting tabs. */
      this.#acknowledge(sessionId, seq);
      return;
    }
    const tab = this.tabs.find((entry) => entry.sessionId === sessionId);
    if (!tab) {
      /* Beyond the bounded early buffer the chunk is dropped
       * and its sequence recorded: acknowledging it now would
       * advance the backend window past dropped output and
       * lose the rest of the stream the same way. The window
       * stalls, bounded, until the tab appears, claims what
       * was kept, acknowledges through the drop, and reports
       * the loss once. */
      this.#early.add(sessionId, { seq, data });
      return;
    }
    const runtime = this.#runtimeFor(tab.key, tab.generation);
    runtime.pendingOutput.push({ sessionId, seq, data });
    this.#pumpOutput(tab.key);
  }

  #onExit(
    sessionId: number,
    code: number | null,
    signal: string | null,
  ): void {
    if (this.#discarded.has(sessionId)) return;
    if (!this.tabs.some((entry) => entry.sessionId === sessionId)) {
      this.#early.addExit(sessionId, code, signal);
      return;
    }
    this.tabs = markExited(this.tabs, sessionId, code, signal);
  }

  #pumpOutput(key: number): void {
    const runtime = this.#runtime.get(key);
    const entry = this.#handlers.get(key);
    if (!runtime || !entry || entry.generation !== runtime.generation) {
      return;
    }
    while (runtime.pendingOutput.length > 0) {
      const chunk = runtime.pendingOutput.shift() as PendingOutput;
      try {
        entry.handler(chunk.data, () =>
          this.#acknowledge(chunk.sessionId, chunk.seq),
        );
      } catch {
        this.#acknowledge(chunk.sessionId, chunk.seq);
        editor.notify("Terminal output could not be displayed");
      }
    }
  }

  /** Forgets a closed session: its early record is dropped
   * and its id remembered, bounded, so late events for it
   * cannot fill the early buffer. */
  #discardSession(sessionId: number): void {
    this.#early.discard(sessionId);
    this.#discarded.add(sessionId);
    if (this.#discarded.size > MAX_TERMINAL_TABS * 4) {
      const oldest = this.#discarded.values().next().value;
      if (oldest !== undefined) this.#discarded.delete(oldest);
    }
  }

  #acknowledge(sessionId: number, seq: number): void {
    void invoke("terminal_ack", { id: sessionId, seq }).catch(
      () => undefined,
    );
  }
}

export const terminal = new TerminalStore();
