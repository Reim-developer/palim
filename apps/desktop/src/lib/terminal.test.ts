/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import {
  EarlyOutputBuffer,
  MAX_EARLY_OUTPUT_BYTES,
  TERMINAL_DEFAULT_HEIGHT,
  TERMINAL_MIN_HEIGHT,
  aggregateScrollback,
  chunkInput,
  clampPanelHeight,
  decodeOutputChunk,
  exitMessage,
  isAllowedTerminalLink,
  markExited,
  nextTitle,
  removeTab,
  terminalKeyDecision,
} from "@/lib/terminal";
import type { KeyBinding } from "@palim/keybindings";
import type { TerminalTab } from "@/lib/terminal";

function tab(key: number, sessionId: number | null, title = "sh"): TerminalTab {
  return {
    key,
    sessionId,
    generation: 0,
    title,
    status: "running",
    exitCode: null,
    exitSignal: null,
    error: "",
  };
}

describe("clampPanelHeight", () => {
  it("keeps the editor room at both ends", () => {
    expect(clampPanelHeight(0, 900)).toBe(TERMINAL_MIN_HEIGHT);
    expect(clampPanelHeight(100000, 900)).toBe(720);
    expect(clampPanelHeight(300, 900)).toBe(300);
    expect(clampPanelHeight(Number.NaN, 900)).toBe(TERMINAL_DEFAULT_HEIGHT);
  });
});

describe("nextTitle", () => {
  it("numbers repeated shell labels", () => {
    expect(nextTitle([], "zsh")).toBe("zsh");
    expect(nextTitle([tab(1, 1, "zsh")], "zsh")).toBe("zsh 2");
    expect(nextTitle([tab(1, 1, "zsh"), tab(2, 2, "zsh 2")], "zsh")).toBe("zsh 3");
    expect(nextTitle([], "  ")).toBe("Terminal");
  });
});

describe("markExited", () => {
  it("marks once and ignores repeats and unknown sessions", () => {
    const tabs = [tab(1, 10), tab(2, 11)];
    const exited = markExited(tabs, 10, 3);
    expect(exited[0]).toMatchObject({ status: "exited", exitCode: 3 });
    expect(exited[1]?.status).toBe("running");
    const again = markExited(exited, 10, 0);
    expect(again[0]?.exitCode).toBe(3);
    expect(markExited(tabs, 999, 0)).toEqual(tabs);
  });

  it("reports signal exits without inventing a code", () => {
    const exited = markExited([tab(1, 10)], 10, null, "Terminated");
    expect(exitMessage(exited[0] as TerminalTab)).toBe(
      "Process exited by signal (Terminated)",
    );
    const unnamed = markExited([tab(1, 10)], 10, null);
    expect(exitMessage(unnamed[0] as TerminalTab)).toBe("Process exited");
    expect(exitMessage(tab(2, 11))).toBe("");
    const coded = markExited([tab(1, 10)], 10, 130);
    expect(exitMessage(coded[0] as TerminalTab)).toBe(
      "Process exited with code 130",
    );
  });
});

describe("removeTab", () => {
  it("activates the neighbor of a closed active tab", () => {
    const tabs = [tab(1, 10), tab(2, 11), tab(3, 12)];
    expect(removeTab(tabs, 2, 2).activeKey).toBe(3);
    expect(removeTab(tabs, 3, 3).activeKey).toBe(2);
    expect(removeTab(tabs, 1, 3).activeKey).toBe(3);
    expect(removeTab([tab(1, 10)], 1, 1)).toEqual({ tabs: [], activeKey: null });
    expect(removeTab(tabs, 99, 2)).toEqual({ tabs, activeKey: 2 });
  });
});

describe("chunkInput", () => {
  it("chunks huge pastes losslessly under the bound", () => {
    const data = "x".repeat(200000);
    const chunks = chunkInput(data);
    expect(chunks.join("")).toBe(data);
    expect(chunks.every((chunk) => chunk.length <= 16384)).toBe(true);
    expect(chunkInput("")).toEqual([]);
  });

  it("never splits a surrogate pair", () => {
    const data = `${"a".repeat(16383)}\u{1f600}${"b".repeat(10)}`;
    const chunks = chunkInput(data);
    expect(chunks.join("")).toBe(data);
    for (const chunk of chunks) {
      const last = chunk.charCodeAt(chunk.length - 1);
      expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
    }
  });
});

describe("decodeOutputChunk", () => {
  it("decodes raw bytes, including invalid UTF-8", () => {
    expect([...decodeOutputChunk(btoa("hello"))]).toEqual([
      104, 101, 108, 108, 111,
    ]);
    const bytes = decodeOutputChunk(btoa("\xff\xfe\x1b[31m"));
    expect([...bytes]).toEqual([255, 254, 27, 91, 51, 49, 109]);
    expect(decodeOutputChunk("").length).toBe(0);
  });
});

describe("aggregateScrollback", () => {
  it("honors the setting within the aggregate bound", () => {
    expect(aggregateScrollback(5000, 1)).toBe(5000);
    expect(aggregateScrollback(5000, 16)).toBe(5000);
    expect(aggregateScrollback(100000, 1)).toBe(100000);
    expect(aggregateScrollback(100000, 16)).toBe(6250);
    expect(aggregateScrollback(0, 4)).toBe(0);
    expect(aggregateScrollback(Number.NaN, 4)).toBe(0);
  });
});

describe("isAllowedTerminalLink", () => {
  it("allows http, https, and mailto only", () => {
    expect(isAllowedTerminalLink("https://example.com/x")).toBe(true);
    expect(isAllowedTerminalLink("http://example.com")).toBe(true);
    expect(isAllowedTerminalLink("mailto:a@example.com")).toBe(true);
    expect(isAllowedTerminalLink("file:///etc/passwd")).toBe(false);
    expect(isAllowedTerminalLink("javascript:alert(1)")).toBe(false);
    expect(isAllowedTerminalLink("vscode://file/etc/passwd")).toBe(false);
    expect(isAllowedTerminalLink("data:text/html,hi")).toBe(false);
    expect(isAllowedTerminalLink("not a url")).toBe(false);
    expect(isAllowedTerminalLink("")).toBe(false);
  });
});

describe("EarlyOutputBuffer", () => {
  it("bounds per-session bytes and claims kept chunks once", () => {
    const buffer = new EarlyOutputBuffer();
    const chunk = new Uint8Array(MAX_EARLY_OUTPUT_BYTES);
    expect(buffer.add(1, { seq: 1, data: chunk }, 1000)).toBe(true);
    expect(buffer.add(1, { seq: 2, data: new Uint8Array(1) }, 1000)).toBe(
      false,
    );
    const claim = buffer.claim(1, 1000);
    expect(claim.chunks).toHaveLength(1);
    expect(claim.overflowed).toBe(true);
    expect(claim.acknowledgeThrough).toBe(2);
    expect(buffer.totalBytes).toBe(0);
    /* Claimed exactly once. */
    expect(buffer.claim(1, 1000)).toEqual({
      chunks: [],
      exit: null,
      overflowed: false,
      acknowledgeThrough: null,
    });
  });

  it("records an all-dropped session so its tab can unstall it", () => {
    const buffer = new EarlyOutputBuffer();
    const chunk = new Uint8Array(MAX_EARLY_OUTPUT_BYTES);
    /* Two sessions fill the total bound; the third session's
     * whole early window is dropped. Its claim must still
     * carry the highest dropped sequence to acknowledge, or
     * the backend window stalls permanently. */
    expect(buffer.add(1, { seq: 1, data: chunk }, 1000)).toBe(true);
    expect(buffer.add(2, { seq: 1, data: chunk }, 1000)).toBe(true);
    for (let seq = 1; seq <= 8; seq += 1) {
      expect(buffer.add(3, { seq, data: new Uint8Array(16) }, 1000)).toBe(
        false,
      );
    }
    const claim = buffer.claim(3, 1000);
    expect(claim.chunks).toEqual([]);
    expect(claim.overflowed).toBe(true);
    expect(claim.acknowledgeThrough).toBe(8);
  });

  it("turns expired chunks into a recorded drop, not a stall", () => {
    const buffer = new EarlyOutputBuffer();
    buffer.add(2, { seq: 1, data: new Uint8Array(4) }, 1000);
    buffer.add(2, { seq: 2, data: new Uint8Array(4) }, 1000);
    const claim = buffer.claim(2, 1000 + 10001);
    expect(claim.chunks).toEqual([]);
    expect(claim.overflowed).toBe(true);
    expect(claim.acknowledgeThrough).toBe(2);
    expect(buffer.totalBytes).toBe(0);
  });

  it("retains an early exit past the chunk expiry", () => {
    const buffer = new EarlyOutputBuffer();
    buffer.add(2, { seq: 1, data: new Uint8Array(4) }, 1000);
    buffer.addExit(2, 3, null, 1000);
    const claim = buffer.claim(2, 1000 + 10001);
    expect(claim.exit).toEqual({ code: 3, signal: null });
    expect(claim.acknowledgeThrough).toBe(1);
    const signal = new EarlyOutputBuffer();
    signal.addExit(7, null, "Hangup", 0);
    expect(signal.claim(7, 1).exit).toEqual({
      code: null,
      signal: "Hangup",
    });
    expect(signal.claim(7, 1).exit).toBeNull();
  });

  it("does not evict a session holding output for tombstones", () => {
    const buffer = new EarlyOutputBuffer();
    const chunk = new Uint8Array(MAX_EARLY_OUTPUT_BYTES);
    /* Session 1 holds kept output and an overflow record.
     * A flood of all-dropped sessions past the session cap
     * evicts tombstones, never session 1's record. */
    expect(buffer.add(1, { seq: 1, data: chunk }, 1000)).toBe(true);
    expect(buffer.add(1, { seq: 2, data: new Uint8Array(1) }, 1000)).toBe(
      false,
    );
    expect(buffer.add(2, { seq: 1, data: chunk }, 1000)).toBe(true);
    for (let id = 3; id <= 90; id += 1) {
      expect(buffer.add(id, { seq: 1, data: new Uint8Array(1) }, 1000)).toBe(
        false,
      );
    }
    const claim = buffer.claim(1, 1000);
    expect(claim.chunks).toHaveLength(1);
    expect(claim.overflowed).toBe(true);
    expect(claim.acknowledgeThrough).toBe(2);
  });

  it("discard clears the whole record", () => {
    const buffer = new EarlyOutputBuffer();
    const chunk = new Uint8Array(MAX_EARLY_OUTPUT_BYTES);
    buffer.add(3, { seq: 1, data: chunk }, 1000);
    buffer.add(3, { seq: 2, data: new Uint8Array(1) }, 1000);
    buffer.addExit(3, 0, null, 1000);
    buffer.discard(3);
    expect(buffer.claim(3, 1000)).toEqual({
      chunks: [],
      exit: null,
      overflowed: false,
      acknowledgeThrough: null,
    });
    expect(buffer.totalBytes).toBe(0);
  });
});

describe("terminalKeyDecision", () => {
  const bindings: KeyBinding[] = [
    {
      command: "toggleTerminal",
      label: "Toggle terminal",
      keys: "space t",
      scope: "normal",
    },
    {
      command: "newTerminal",
      label: "New terminal",
      keys: "ctrl+alt+`",
      scope: "global",
    },
    { command: "save", label: "Save", keys: "ctrl+s", scope: "global" },
  ];

  it("dispatches a rebound chord and passes shell keys", () => {
    expect(terminalKeyDecision(bindings, "ctrl+alt+`", "")).toEqual({
      action: "dispatch",
      command: "newTerminal",
    });
    expect(terminalKeyDecision(bindings, "ctrl+s", "")).toEqual({
      action: "pass",
    });
    expect(terminalKeyDecision(bindings, "a", "")).toEqual({
      action: "pass",
    });
  });

  it("supports a three-chord sequence and forgets an expired prefix", () => {
    const three: KeyBinding[] = [
      {
        command: "toggleTerminal",
        label: "Toggle terminal",
        keys: "space t t",
        scope: "normal",
      },
    ];
    expect(terminalKeyDecision(three, "space", "")).toEqual({
      action: "pending",
      pending: "space",
    });
    expect(terminalKeyDecision(three, "t", "space")).toEqual({
      action: "pending",
      pending: "space t",
    });
    expect(terminalKeyDecision(three, "t", "space t")).toEqual({
      action: "dispatch",
      command: "toggleTerminal",
    });
    /* Within the timeout an unknown completion is swallowed;
     * after expiry Ctrl+C belongs to the shell again. */
    expect(terminalKeyDecision(three, "ctrl+c", "space")).toEqual({
      action: "swallow",
    });
    expect(terminalKeyDecision(three, "ctrl+c", "space", true)).toEqual({
      action: "pass",
    });
  });

  it("keeps a pending sequence across a lone modifier", () => {
    const modified: KeyBinding[] = [
      {
        command: "toggleTerminal",
        label: "Toggle terminal",
        keys: "space ctrl+t",
        scope: "normal",
      },
      {
        command: "newTerminal",
        label: "New terminal",
        keys: "space t ctrl+shift+t",
        scope: "normal",
      },
    ];
    expect(terminalKeyDecision(modified, "", "space")).toEqual({
      action: "pending",
      pending: "space",
    });
    expect(terminalKeyDecision(modified, "ctrl+t", "space")).toEqual({
      action: "dispatch",
      command: "toggleTerminal",
    });
    expect(terminalKeyDecision(modified, "", "space t")).toEqual({
      action: "pending",
      pending: "space t",
    });
    expect(
      terminalKeyDecision(modified, "ctrl+shift+t", "space t"),
    ).toEqual({ action: "dispatch", command: "newTerminal" });
    expect(terminalKeyDecision(modified, "", "")).toEqual({
      action: "pass",
    });
    expect(terminalKeyDecision(modified, "", "space", true)).toEqual({
      action: "pass",
    });
  });

  it("supports a sequence rebound in normal scope", () => {
    expect(terminalKeyDecision(bindings, "space", "")).toEqual({
      action: "pending",
      pending: "space",
    });
    expect(terminalKeyDecision(bindings, "t", "space")).toEqual({
      action: "dispatch",
      command: "toggleTerminal",
    });
    expect(terminalKeyDecision(bindings, "x", "space")).toEqual({
      action: "swallow",
    });
  });
});
