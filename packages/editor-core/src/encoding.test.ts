/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import {
  applyLineEnding,
  decodeBytes,
  detectEncoding,
  detectLineEnding,
  encodeText,
} from "./encoding";
import { ENCODINGS } from "./types";

describe("preview encoding", () => {
  it("detects byte order marks and UTF-16 without one", () => {
    expect(detectEncoding(new Uint8Array([0xef, 0xbb, 0xbf, 0x61]))).toBe(
      "UTF-8 BOM",
    );
    expect(
      detectEncoding(encodeText("hello world, plain ascii", "UTF-16 LE")),
    ).toBe("UTF-16 LE");
    const noBom = encodeText("hello world, plain ascii", "UTF-16 BE").slice(2);
    expect(detectEncoding(noBom)).toBe("UTF-16 BE");
    expect(detectEncoding(new TextEncoder().encode("xin chào"))).toBe("UTF-8");
    expect(detectEncoding(new Uint8Array([0x63, 0x61, 0x66, 0xe9]))).toBe(
      "Windows-1252",
    );
  });

  it("round-trips every supported encoding", () => {
    const samples: Record<string, string> = {
      "UTF-8": "xin chào 🎉",
      "UTF-8 BOM": "xin chào 🎉",
      "UTF-16 LE": "xin chào 🎉",
      "UTF-16 BE": "xin chào 🎉",
      "UTF-32 LE": "xin chào 🎉",
      "UTF-32 BE": "xin chào 🎉",
      "Windows-1252": "café — naïve",
      "Windows-1258": "tiếng Việt",
      Shift_JIS: "こんにちは",
      GBK: "你好世界",
      Big5: "你好世界",
      "EUC-KR": "안녕하세요",
    };
    for (const encoding of ENCODINGS) {
      const text = samples[encoding] ?? "";
      const decoded = decodeBytes(encodeText(text, encoding), encoding);
      expect(decoded.text, encoding).toBe(text);
      expect(decoded.decodeErrors, encoding).toBe(false);
    }
  });

  it("reports replaced sequences and refuses unmappable characters", () => {
    const decoded = decodeBytes(new Uint8Array([0x61, 0xff, 0x62]), "UTF-8");
    expect(decoded.decodeErrors).toBe(true);
    expect(decoded.text).toContain("�");
    expect(() => encodeText("🎉", "Windows-1252")).toThrow(
      /cannot be represented/,
    );
  });

  it("detects and applies line endings", () => {
    expect(detectLineEnding("a\r\nb\r\nc\n")).toBe("CRLF");
    expect(detectLineEnding("a\nb\nc\r\n")).toBe("LF");
    expect(detectLineEnding("no newline")).toBe("LF");
    expect(applyLineEnding("a\nb\r\n", "CRLF")).toBe("a\r\nb\r\n");
    expect(applyLineEnding("a\r\nb\n", "LF")).toBe("a\nb\n");
  });
});
