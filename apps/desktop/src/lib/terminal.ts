/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Pure terminal panel logic: session tab state, panel sizing,
 * input chunking, and output decoding. The store in
 * state/terminal.svelte.ts owns effects; everything here is a
 * function of its arguments so the hostile cases (exit twice,
 * close the active tab, huge paste) are unit-testable. */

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
  /** Plain failure message when status is "error". */
  error: string;
}

export const TERMINAL_DEFAULT_HEIGHT = 280;
export const TERMINAL_MIN_HEIGHT = 120;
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
): TerminalTab[] {
  return tabs.map((tab) =>
    tab.sessionId === sessionId && tab.status !== "exited"
      ? { ...tab, status: "exited" as const, exitCode: code }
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
  return tab.exitCode === null
    ? "Process exited"
    : `Process exited with code ${tab.exitCode}`;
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
