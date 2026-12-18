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
/** How long early output or an early exit waits for its tab. */
export const EARLY_OUTPUT_TTL_MS = 10000;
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

interface EarlyEntry {
  chunks: EarlyOutputChunk[];
  bytes: number;
  expiresAt: number;
}

/** Output and exits that arrive before the spawn command
 * returns the session id. Bounded per session and in total,
 * and entries expire: output for a session whose tab never
 * appears is dropped, never held for the life of the panel.
 * Unacknowledged chunks pause the backend window, so the
 * per-session bound cannot be exceeded by a live session.
 * A chunk that does not fit is never acknowledged: the
 * backend window stalls instead of advancing past dropped
 * output, and the overflow is recorded so the tab can say
 * plainly that early output was lost. */
export class EarlyOutputBuffer {
  #entries = new Map<number, EarlyEntry>();
  #exits = new Map<
    number,
    { code: number | null; signal: string | null; expiresAt: number }
  >();
  #totalBytes = 0;
  #overflowed = new Set<number>();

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
    const entry = this.#entries.get(sessionId) ?? {
      chunks: [],
      bytes: 0,
      expiresAt: now + EARLY_OUTPUT_TTL_MS,
    };
    if (
      entry.bytes + chunk.data.length > MAX_EARLY_OUTPUT_BYTES ||
      this.#totalBytes + chunk.data.length > MAX_EARLY_TOTAL_BYTES
    ) {
      if (this.#overflowed.size >= MAX_TERMINAL_TABS) {
        const oldest = this.#overflowed.values().next().value;
        if (oldest !== undefined) this.#overflowed.delete(oldest);
      }
      this.#overflowed.add(sessionId);
      return false;
    }
    entry.chunks.push(chunk);
    entry.bytes += chunk.data.length;
    entry.expiresAt = now + EARLY_OUTPUT_TTL_MS;
    this.#entries.set(sessionId, entry);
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
    if (this.#exits.size >= MAX_TERMINAL_TABS && !this.#exits.has(sessionId)) {
      const oldest = this.#exits.keys().next().value;
      if (oldest !== undefined) this.#exits.delete(oldest);
    }
    this.#exits.set(sessionId, {
      code,
      signal,
      expiresAt: now + EARLY_OUTPUT_TTL_MS,
    });
  }

  take(sessionId: number, now: number = Date.now()): EarlyOutputChunk[] {
    this.#prune(now);
    const entry = this.#entries.get(sessionId);
    if (!entry) return [];
    this.#entries.delete(sessionId);
    this.#totalBytes -= entry.bytes;
    return entry.chunks;
  }

  /** Whether output for this session overflowed the early
   * buffer and was dropped unacknowledged. Read once, when
   * the tab appears, so the loss is reported exactly once. */
  takeOverflow(sessionId: number): boolean {
    const overflowed = this.#overflowed.has(sessionId);
    this.#overflowed.delete(sessionId);
    return overflowed;
  }

  takeExit(
    sessionId: number,
    now: number = Date.now(),
  ): { code: number | null; signal: string | null } | null {
    this.#prune(now);
    const exit = this.#exits.get(sessionId);
    if (!exit) return null;
    this.#exits.delete(sessionId);
    return { code: exit.code, signal: exit.signal };
  }

  discard(sessionId: number): void {
    const entry = this.#entries.get(sessionId);
    if (entry) {
      this.#entries.delete(sessionId);
      this.#totalBytes -= entry.bytes;
    }
    this.#exits.delete(sessionId);
    this.#overflowed.delete(sessionId);
  }

  #prune(now: number): void {
    for (const [sessionId, entry] of this.#entries) {
      if (entry.expiresAt <= now) {
        this.#entries.delete(sessionId);
        this.#totalBytes -= entry.bytes;
      }
    }
    for (const [sessionId, exit] of this.#exits) {
      if (exit.expiresAt <= now) this.#exits.delete(sessionId);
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
