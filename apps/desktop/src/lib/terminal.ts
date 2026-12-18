/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Pure terminal panel logic: session tab state, panel sizing,
 * input chunking, output decoding, link policy, and the
 * early-output buffer. The store in state/terminal.svelte.ts
 * owns effects; everything here is a function of its arguments
 * so the hostile cases (exit twice, close the active tab,
 * huge paste, a rebound sequence) are unit-testable. */

import { TERMINAL_COMMANDS, sequenceStep } from "@palim/keybindings";
import type { CommandId, KeyBinding } from "@palim/keybindings";

export type TerminalStatus = "starting" | "running" | "exited" | "error";

export interface TerminalTab {
  /** Local identity, stable across restart generations. */
  key: number;
  /** Backend session id, null until the shell has started. */
  sessionId: number | null;
  /** Restart count; the view remounts when it changes. */
  generation: number;
  title: string;
  status: TerminalStatus;
  /** Exit code once exited; null while running or when the
   * process died by signal. */
  exitCode: number | null;
  /** Signal name when the process died by signal. */
  exitSignal: string | null;
  /** Plain failure message when status is "error". */
  error: string;
}

export const TERMINAL_DEFAULT_HEIGHT = 280;
export const TERMINAL_MIN_HEIGHT = 120;
/** Most terminal tabs at once; matches the backend cap. */
export const MAX_TERMINAL_TABS = 16;
/** Scrollback lines kept across all sessions. The per-session
 * setting is honored within this aggregate bound. */
export const MAX_TOTAL_SCROLLBACK = 100000;
/** Early output buffered per session before its tab learns the
 * session id: one acknowledgement window of backend chunks. */
export const MAX_EARLY_OUTPUT_BYTES = 8 * 16 * 1024;
/** Early output buffered across all unknown sessions. */
export const MAX_EARLY_TOTAL_BYTES = 256 * 1024;
/** How long early output is kept for its tab. After that the
 * chunks are dropped, but the record of the drop (and an early
 * exit) is retained for one more interval so the tab can
 * still acknowledge the loss and unstall delivery. */
export const EARLY_OUTPUT_TTL_MS = 10000;
/** Most unknown sessions tracked early at once, tombstone
 * records included. Real unclaimed sessions are bounded by
 * the tab cap; the headroom is for sessions whose tab is
 * still starting while others finish. */
export const MAX_EARLY_SESSIONS = 64;
/** Input queued in the interface per session, in characters.
 * Beyond this a paste is refused plainly instead of growing
 * without bound behind a program that is not reading. */
export const MAX_QUEUED_INPUT_CHARS = 4 * 1024 * 1024;
/** Largest single input write; matches the backend bound. */
export const TERMINAL_MAX_INPUT_BYTES = 64 * 1024;
/** Input chunk size for pastes, safely under the backend bound
 * even for multi-byte text. */
export const TERMINAL_INPUT_CHUNK = 16 * 1024;

/** Panel height clamped so the editor always keeps room. */
export function clampPanelHeight(height: number, viewportHeight: number): number {
  const max = Math.max(TERMINAL_MIN_HEIGHT, Math.floor(viewportHeight * 0.8));
  if (!Number.isFinite(height)) return TERMINAL_DEFAULT_HEIGHT;
  return Math.min(max, Math.max(TERMINAL_MIN_HEIGHT, Math.round(height)));
}

/** Tab title for a shell label, numbered when it repeats:
 * "zsh", "zsh 2", "zsh 3". */
export function nextTitle(tabs: readonly TerminalTab[], label: string): string {
  const base = label.trim() || "Terminal";
  const taken = new Set(tabs.map((tab) => tab.title));
  if (!taken.has(base)) return base;
  for (let suffix = 2; ; suffix += 1) {
    const candidate = `${base} ${suffix}`;
    if (!taken.has(candidate)) return candidate;
  }
}

/** Marks a session exited. An exit reported twice, or for an
 * unknown session, changes nothing: the exit state shows once. */
export function markExited(
  tabs: readonly TerminalTab[],
  sessionId: number,
  code: number | null,
  signal: string | null = null,
): TerminalTab[] {
  return tabs.map((tab) =>
    tab.sessionId === sessionId && tab.status !== "exited"
      ? { ...tab, status: "exited" as const, exitCode: code, exitSignal: signal }
      : tab,
  );
}

/** Removes a tab and chooses the next active tab: the neighbor
 * that takes its place, else the previous one, else none. */
export function removeTab(
  tabs: readonly TerminalTab[],
  key: number,
  activeKey: number | null,
): { tabs: TerminalTab[]; activeKey: number | null } {
  const index = tabs.findIndex((tab) => tab.key === key);
  if (index === -1) return { tabs: [...tabs], activeKey };
  const next = tabs.filter((tab) => tab.key !== key);
  if (activeKey !== key) return { tabs: next, activeKey };
  const neighbor = next[index] ?? next[index - 1] ?? null;
  return { tabs: next, activeKey: neighbor?.key ?? null };
}

/** Splits input into chunks under the backend byte bound,
 * never splitting a surrogate pair. */
export function chunkInput(
  data: string,
  maxChars: number = TERMINAL_INPUT_CHUNK,
): string[] {
  if (data.length === 0) return [];
  const limit = Math.max(1, maxChars);
  const chunks: string[] = [];
  let start = 0;
  while (start < data.length) {
    let end = Math.min(data.length, start + limit);
    if (end < data.length) {
      const code = data.charCodeAt(end - 1);
      if (code >= 0xd800 && code <= 0xdbff) end -= 1;
      if (end === start) end = start + 1;
    }
    chunks.push(data.slice(start, end));
    start = end;
  }
  return chunks;
}

/** Decodes one base64 output chunk to raw bytes. Terminal
 * output is bytes, not text: a chunk may end inside a UTF-8
 * character, and the terminal emulator reassembles it. */
export function decodeOutputChunk(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

/** Exit line shown once under an exited terminal. */
export function exitMessage(tab: TerminalTab): string {
  if (tab.status !== "exited") return "";
  if (tab.exitSignal) return `Process exited by signal (${tab.exitSignal})`;
  return tab.exitCode === null
    ? "Process exited"
    : `Process exited with code ${tab.exitCode}`;
}

/** Scrollback for one session: the configured lines, reduced
 * when many sessions would exceed the aggregate bound. */
export function aggregateScrollback(
  configured: number,
  sessionCount: number,
): number {
  if (!Number.isFinite(configured) || configured <= 0) return 0;
  const sessions = Math.max(1, Math.floor(sessionCount) || 1);
  return Math.min(
    Math.floor(configured),
    Math.floor(MAX_TOTAL_SCROLLBACK / sessions),
  );
}

/** Whether a terminal link may be opened. Terminal output is
 * untrusted text: only http, https, and mailto links open,
 * never file, javascript, or application schemes. */
export function isAllowedTerminalLink(uri: string): boolean {
  try {
    const url = new URL(uri);
    return (
      url.protocol === "http:" ||
      url.protocol === "https:" ||
      url.protocol === "mailto:"
    );
  } catch {
    return false;
  }
}

export interface EarlyOutputChunk {
  seq: number;
  data: Uint8Array;
}

/** What a tab claims when it learns its session id: the kept
 * chunks, an early exit, whether output was lost, and the
 * highest dropped or expired sequence. Acknowledging through
 * that sequence is what unstalls the backend window after a
 * loss; without it a session whose early output was all
 * dropped, or expired before the tab appeared, would wait
 * for acknowledgements that can never come. */
export interface EarlyClaim {
  chunks: EarlyOutputChunk[];
  exit: { code: number | null; signal: string | null } | null;
  overflowed: boolean;
  acknowledgeThrough: number | null;
}

interface EarlyEntry {
  chunks: EarlyOutputChunk[];
  bytes: number;
  /** Kept chunks expire at this time. */
  expiresAt: number;
  /** The whole record, tombstone included, is retained until
   * this time so a late tab can still claim the loss. */
  retainUntil: number;
  /** Highest sequence dropped on overflow or expired. */
  droppedThrough: number | null;
  overflowed: boolean;
  exit: { code: number | null; signal: string | null } | null;
}

/** Output and exits that arrive before the spawn command
 * returns the session id. Bounded per session, in total, and
 * in session count. A chunk that does not fit is dropped
 * unacknowledged for now: acknowledging it before the tab
 * appears would advance the backend window past dropped
 * output and lose the rest of the stream the same way, so
 * the window stalls, bounded, and the highest dropped
 * sequence is recorded. When the tab appears it claims the
 * kept chunks, acknowledges through the dropped sequence,
 * and reports the loss once; delivery then resumes. Kept
 * chunks that expire before the tab appears become a
 * recorded drop the same way, and an early exit is retained
 * past the chunk expiry, so neither expiry can stall or
 * strand a session. The store discards closed session ids,
 * so entries here are sessions whose tab is still starting,
 * at most one per tab; the session cap is headroom, and
 * eviction under it takes the oldest tombstone record first,
 * never a session still holding kept output while a
 * tombstone can go instead. */
export class EarlyOutputBuffer {
  #entries = new Map<number, EarlyEntry>();
  #totalBytes = 0;

  get size(): number {
    return this.#entries.size;
  }

  get totalBytes(): number {
    return this.#totalBytes;
  }

  add(
    sessionId: number,
    chunk: EarlyOutputChunk,
    now: number = Date.now(),
  ): boolean {
    this.#prune(now);
    const entry = this.#entryFor(sessionId, now);
    entry.retainUntil = Math.max(
      entry.retainUntil,
      now + 2 * EARLY_OUTPUT_TTL_MS,
    );
    if (
      entry.bytes + chunk.data.length > MAX_EARLY_OUTPUT_BYTES ||
      this.#totalBytes + chunk.data.length > MAX_EARLY_TOTAL_BYTES
    ) {
      entry.overflowed = true;
      entry.droppedThrough = Math.max(
        entry.droppedThrough ?? 0,
        chunk.seq,
      );
      return false;
    }
    entry.chunks.push(chunk);
    entry.bytes += chunk.data.length;
    entry.expiresAt = now + EARLY_OUTPUT_TTL_MS;
    this.#totalBytes += chunk.data.length;
    return true;
  }

  addExit(
    sessionId: number,
    code: number | null,
    signal: string | null,
    now: number = Date.now(),
  ): void {
    this.#prune(now);
    const entry = this.#entryFor(sessionId, now);
    /* The first exit is the exit; a repeat changes nothing. */
    entry.exit ??= { code, signal };
    entry.retainUntil = Math.max(
      entry.retainUntil,
      now + 2 * EARLY_OUTPUT_TTL_MS,
    );
  }

  /** Claims everything recorded for a session, exactly once.
   * The caller acknowledges through `acknowledgeThrough`
   * when it is set, shows the kept chunks, reports
   * `overflowed` once, and applies the early exit. */
  claim(sessionId: number, now: number = Date.now()): EarlyClaim {
    this.#prune(now);
    const entry = this.#entries.get(sessionId);
    if (!entry) {
      return {
        chunks: [],
        exit: null,
        overflowed: false,
        acknowledgeThrough: null,
      };
    }
    this.#entries.delete(sessionId);
    this.#totalBytes -= entry.bytes;
    return {
      chunks: entry.chunks,
      exit: entry.exit,
      overflowed: entry.overflowed,
      acknowledgeThrough: entry.droppedThrough,
    };
  }

  discard(sessionId: number): void {
    const entry = this.#entries.get(sessionId);
    if (entry) {
      this.#entries.delete(sessionId);
      this.#totalBytes -= entry.bytes;
    }
  }

  #entryFor(sessionId: number, now: number): EarlyEntry {
    const existing = this.#entries.get(sessionId);
    if (existing) return existing;
    if (this.#entries.size >= MAX_EARLY_SESSIONS) this.#evictOldest();
    const entry: EarlyEntry = {
      chunks: [],
      bytes: 0,
      expiresAt: now + EARLY_OUTPUT_TTL_MS,
      retainUntil: now + 2 * EARLY_OUTPUT_TTL_MS,
      droppedThrough: null,
      overflowed: false,
      exit: null,
    };
    this.#entries.set(sessionId, entry);
    return entry;
  }

  /** Frees one slot at the session cap: the oldest tombstone
   * (a record holding no kept output) goes first, so a
   * session still holding output for its tab is evicted only
   * when every tracked session is. */
  #evictOldest(): void {
    let oldest: number | undefined;
    for (const [sessionId, entry] of this.#entries) {
      oldest ??= sessionId;
      if (entry.bytes === 0) {
        oldest = sessionId;
        break;
      }
    }
    if (oldest !== undefined) this.discard(oldest);
  }

  #prune(now: number): void {
    for (const [sessionId, entry] of this.#entries) {
      if (entry.chunks.length > 0 && entry.expiresAt <= now) {
        /* Expired kept output is a recorded drop, exactly
         * like overflow: the tab acknowledges through it and
         * the loss is reported, instead of the window
         * stalling on chunks nobody holds any more. */
        const highest = Math.max(
          ...entry.chunks.map((chunk) => chunk.seq),
        );
        entry.droppedThrough = Math.max(
          entry.droppedThrough ?? 0,
          highest,
        );
        entry.overflowed = true;
        entry.chunks = [];
        this.#totalBytes -= entry.bytes;
        entry.bytes = 0;
      }
      if (entry.retainUntil <= now) this.#entries.delete(sessionId);
    }
  }
}

export type TerminalKeyDecision =
  | { action: "dispatch"; command: CommandId }
  | { action: "pending"; pending: string }
  | { action: "swallow" }
  | { action: "pass" };

/** What a chord inside the terminal means. Only the toggle and
 * new-terminal commands are intercepted; everything else
 * belongs to the shell. Both commands work however they are
 * rebound: a single chord, a sequence of up to three chords
 * (each prefix chord is held, the completion dispatches, an
 * unknown completion is swallowed rather than typed into the
 * shell), and either binding scope, because terminal focus is
 * its own surface. An expired pending prefix is forgotten
 * first, so the chord is read fresh: a late Ctrl+C still
 * interrupts the shell. A lone modifier (empty chord) leaves
 * a live prefix pending: it is the first half of a modified
 * second or third chord, not a cancellation. */
export function terminalKeyDecision(
  bindings: readonly KeyBinding[],
  chord: string,
  pending: string,
  pendingExpired = false,
): TerminalKeyDecision {
  const livePending = pendingExpired ? "" : pending;
  if (!chord) {
    return livePending
      ? { action: "pending", pending: livePending }
      : { action: "pass" };
  }
  const step = sequenceStep(bindings, livePending, chord, "normal", (binding) =>
    TERMINAL_COMMANDS.has(binding.command),
  );
  if (step.action === "dispatch") {
    return { action: "dispatch", command: step.binding.command };
  }
  if (step.action === "pending") {
    return { action: "pending", pending: step.pending };
  }
  return livePending ? { action: "swallow" } : { action: "pass" };
}

/* Strata theme for the terminal emulator: warm ink on the
 * sheet color, vermilion cursor, syntax colors as ANSI. */
export const TERMINAL_THEME = {
  background: "#1d1a14",
  foreground: "#e9e1cf",
  cursor: "#e07840",
  cursorAccent: "#1d1a14",
  selectionBackground: "rgba(224, 120, 64, 0.30)",
  black: "#332d20",
  red: "#e06c5c",
  green: "#9ab86a",
  yellow: "#d9b45c",
  blue: "#6a9fd8",
  magenta: "#d17ba8",
  cyan: "#5fb3a1",
  white: "#c9bfa8",
  brightBlack: "#6b6350",
  brightRed: "#e58a55",
  brightGreen: "#a8bf7a",
  brightYellow: "#f0c297",
  brightBlue: "#7fb0d8",
  brightMagenta: "#c99bd8",
  brightCyan: "#6fc3b8",
  brightWhite: "#e9e1cf",
} as const;
