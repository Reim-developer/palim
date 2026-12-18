/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import {
  TERMINAL_DEFAULT_HEIGHT,
  TERMINAL_MIN_HEIGHT,
  chunkInput,
  clampPanelHeight,
  decodeOutputChunk,
  exitMessage,
  markExited,
  nextTitle,
  removeTab,
} from "@/lib/terminal";
import type { TerminalTab } from "@/lib/terminal";

function tab(key: number, sessionId: number | null, title = "sh"): TerminalTab {
  return {
    key,
    sessionId,
    generation: 0,
    title,
    status: "running",
    exitCode: null,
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
    const exited = markExited([tab(1, 10)], 10, null);
    expect(exitMessage(exited[0] as TerminalTab)).toBe("Process exited");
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
