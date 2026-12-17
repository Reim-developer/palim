/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Encoding detection, decoding, and encoding for the in-memory
 * preview, mirroring the Rust core: byte order marks first, then
 * UTF-16 NUL patterns, then valid UTF-8, then a Windows-1252
 * heuristic fallback. Decoding reports whether invalid sequences
 * were replaced; encoding fails on characters the target cannot
 * represent instead of substituting placeholders. */

/// <reference path="./windows-1258.d.ts" />
import { TextEncoder as LegacyTextEncoder } from "@kayahr/text-encoding/no-encodings";
import "@kayahr/text-encoding/encodings/windows-1252.js";
import "@kayahr/text-encoding/encodings/shift_jis.js";
import "@kayahr/text-encoding/encodings/gbk.js";
import "@kayahr/text-encoding/encodings/big5.js";
import "@kayahr/text-encoding/encodings/euc-kr.js";
import "@kayahr/text-encoding/encodings/utf-16le.js";
import "@kayahr/text-encoding/encodings/utf-16be.js";
import { encode as encodeWindows1258 } from "windows-1258";
import type { Encoding } from "./types";

export interface DecodedText {
  text: string;
  decodeErrors: boolean;
}

const LEGACY_LABELS: Partial<Record<Encoding, string>> = {
  "Windows-1252": "windows-1252",
  "Windows-1258": "windows-1258",
  Shift_JIS: "shift_jis",
  GBK: "gbk",
  Big5: "big5",
  "EUC-KR": "euc-kr",
};

function startsWith(bytes: Uint8Array, prefix: readonly number[]): boolean {
  return prefix.every((byte, index) => bytes[index] === byte);
}

/** How an encoding decision was reached, mirroring the Rust
 * core's Detection labels. */
export type Detection =
  | "byte order mark"
  | "valid UTF-8"
  | "detected, may be wrong"
  | "chosen by user";

export interface DetectedEncoding {
  encoding: Encoding;
  detection: Detection;
}

/** Detects the encoding of a byte sample, as the Rust core does. */
export function detectEncoding(sample: Uint8Array): Encoding {
  return detectEncodingInfo(sample).encoding;
}

/** Detection with its basis, so a guess is never shown as fact. */
export function detectEncodingInfo(sample: Uint8Array): DetectedEncoding {
  const bom = (encoding: Encoding): DetectedEncoding => ({
    encoding,
    detection: "byte order mark",
  });
  if (startsWith(sample, [0xff, 0xfe, 0x00, 0x00])) return bom("UTF-32 LE");
  if (startsWith(sample, [0x00, 0x00, 0xfe, 0xff])) return bom("UTF-32 BE");
  if (startsWith(sample, [0xef, 0xbb, 0xbf])) return bom("UTF-8 BOM");
  if (startsWith(sample, [0xff, 0xfe])) return bom("UTF-16 LE");
  if (startsWith(sample, [0xfe, 0xff])) return bom("UTF-16 BE");
  if (sample.length === 0) {
    return { encoding: "UTF-8", detection: "valid UTF-8" };
  }
  const quads = Math.floor(sample.length / 4);
  if (quads >= 8) {
    let le = 0;
    let be = 0;
    for (let i = 0; i < quads; i += 1) {
      const a = sample[i * 4] ?? 0;
      const b = sample[i * 4 + 1] ?? 0;
      const c = sample[i * 4 + 2] ?? 0;
      const d = sample[i * 4 + 3] ?? 0;
      if (a !== 0 && b === 0 && c === 0 && d === 0) le += 1;
      if (a === 0 && b === 0 && c === 0 && d !== 0) be += 1;
    }
    if (le * 2 > quads) {
      return { encoding: "UTF-32 LE", detection: "detected, may be wrong" };
    }
    if (be * 2 > quads) {
      return { encoding: "UTF-32 BE", detection: "detected, may be wrong" };
    }
  }
  const pairs = Math.floor(sample.length / 2);
  if (pairs >= 8) {
    let evenZeros = 0;
    let oddZeros = 0;
    for (let i = 0; i < pairs; i += 1) {
      if (sample[i * 2] === 0) evenZeros += 1;
      if (sample[i * 2 + 1] === 0) oddZeros += 1;
    }
    if (oddZeros * 2 > pairs && evenZeros * 8 < pairs) {
      return { encoding: "UTF-16 LE", detection: "detected, may be wrong" };
    }
    if (evenZeros * 2 > pairs && oddZeros * 8 < pairs) {
      return { encoding: "UTF-16 BE", detection: "detected, may be wrong" };
    }
  }
  try {
    new TextDecoder("utf-8", { fatal: true }).decode(sample);
    return { encoding: "UTF-8", detection: "valid UTF-8" };
  } catch {
    return { encoding: "Windows-1252", detection: "detected, may be wrong" };
  }
}

function decodeUtf32(bytes: Uint8Array, littleEndian: boolean): DecodedText {
  const body =
    littleEndian && startsWith(bytes, [0xff, 0xfe, 0x00, 0x00])
      ? bytes.slice(4)
      : !littleEndian && startsWith(bytes, [0x00, 0x00, 0xfe, 0xff])
        ? bytes.slice(4)
        : bytes;
  const view = new DataView(body.buffer, body.byteOffset, body.byteLength);
  let decodeErrors = body.length % 4 !== 0;
  let text = "";
  for (let offset = 0; offset + 4 <= body.length; offset += 4) {
    const codePoint = view.getUint32(offset, littleEndian);
    if (codePoint > 0x10ffff || (codePoint >= 0xd800 && codePoint <= 0xdfff)) {
      text += "\uFFFD";
      decodeErrors = true;
    } else {
      text += String.fromCodePoint(codePoint);
    }
  }
  if (decodeErrors && body.length % 4 !== 0) text += "\uFFFD";
  return { text, decodeErrors };
}

/** Decodes bytes as `encoding`, reporting replaced sequences. */
export function decodeBytes(
  bytes: Uint8Array,
  encoding: Encoding,
): DecodedText {
  if (encoding === "UTF-32 LE") return decodeUtf32(bytes, true);
  if (encoding === "UTF-32 BE") return decodeUtf32(bytes, false);
  const label =
    encoding === "UTF-8" || encoding === "UTF-8 BOM"
      ? "utf-8"
      : encoding === "UTF-16 LE"
        ? "utf-16le"
        : encoding === "UTF-16 BE"
          ? "utf-16be"
          : LEGACY_LABELS[encoding];
  if (!label) throw new Error(`unsupported encoding ${encoding}`);
  const body =
    encoding === "UTF-8 BOM" && startsWith(bytes, [0xef, 0xbb, 0xbf])
      ? bytes.slice(3)
      : bytes;
  try {
    const text = new TextDecoder(label, { fatal: true }).decode(body);
    return {
      text: encoding === "Windows-1258" ? text.normalize("NFC") : text,
      decodeErrors: false,
    };
  } catch {
    const text = new TextDecoder(label).decode(body);
    return {
      text: encoding === "Windows-1258" ? text.normalize("NFC") : text,
      decodeErrors: true,
    };
  }
}

/* Legacy encoding is library work: @kayahr/text-encoding for
 * the WHATWG legacy set and the windows-1258 package for
 * Vietnamese. The only local logic is the windows-1258
 * grapheme transform below: its index stores a precomposed
 * vowel as a base byte plus a combining tone byte, so the
 * encoder accepts "ê" + combining acute but not "ế" itself.
 * Each grapheme is therefore offered to the library in the
 * decomposed forms it can encode; the codec itself, including
 * its error on unmappable characters, is the library's. */

function encodeWindows1258Text(text: string): Uint8Array {
  const out: number[] = [];
  const segmenter = new Intl.Segmenter(undefined, { granularity: "grapheme" });
  for (const { segment } of segmenter.segment(text)) {
    const parts = Array.from(segment.normalize("NFD"));
    const candidates = [segment, segment.normalize("NFD")];
    for (let skip = 1; skip < parts.length; skip += 1) {
      const base = ((parts[0] ?? "") + (parts[skip] ?? "")).normalize("NFC");
      const rest = parts.filter((_, index) => index !== 0 && index !== skip);
      candidates.push(base + rest.join(""));
    }
    let encoded: Uint16Array | null = null;
    for (const candidate of candidates) {
      try {
        encoded = encodeWindows1258(candidate);
        break;
      } catch {
        /* Try the next decomposition. */
      }
    }
    if (!encoded) {
      throw new Error(
        `character ${JSON.stringify(segment)} cannot be represented in Windows-1258`,
      );
    }
    out.push(...encoded);
  }
  return new Uint8Array(out);
}

function encodeLegacy(text: string, encoding: Encoding): Uint8Array {
  if (encoding === "Windows-1258") return encodeWindows1258Text(text);
  const label = LEGACY_LABELS[encoding];
  if (!label) throw new Error(`unsupported encoding ${encoding}`);
  try {
    return new LegacyTextEncoder(label).encode(text);
  } catch {
    const bad = Array.from(text).find((char) => {
      try {
        new LegacyTextEncoder(label).encode(char);
        return false;
      } catch {
        return true;
      }
    });
    throw new Error(
      `character ${JSON.stringify(bad ?? "")} cannot be represented in ${encoding}`,
    );
  }
}

/** Encodes text as `encoding`, with a byte order mark where the
 * encoding carries one. Throws on unmappable characters. */
export function encodeText(text: string, encoding: Encoding): Uint8Array {
  switch (encoding) {
    case "UTF-8":
      return new TextEncoder().encode(text);
    case "UTF-8 BOM": {
      const body = new TextEncoder().encode(text);
      const out = new Uint8Array(body.length + 3);
      out.set([0xef, 0xbb, 0xbf]);
      out.set(body, 3);
      return out;
    }
    case "UTF-16 LE":
    case "UTF-16 BE": {
      const littleEndian = encoding === "UTF-16 LE";
      const body = new LegacyTextEncoder(
        littleEndian ? "utf-16le" : "utf-16be",
      ).encode(text);
      const out = new Uint8Array(2 + body.length);
      out[0] = littleEndian ? 0xff : 0xfe;
      out[1] = littleEndian ? 0xfe : 0xff;
      out.set(body, 2);
      return out;
    }
    case "UTF-32 LE":
    case "UTF-32 BE": {
      const littleEndian = encoding === "UTF-32 LE";
      const chars = Array.from(text);
      const out = new Uint8Array(4 + chars.length * 4);
      out.set(
        littleEndian ? [0xff, 0xfe, 0x00, 0x00] : [0x00, 0x00, 0xfe, 0xff],
      );
      const view = new DataView(out.buffer);
      chars.forEach((char, index) => {
        view.setUint32(4 + index * 4, char.codePointAt(0) ?? 0, littleEndian);
      });
      return out;
    }
    default:
      return encodeLegacy(text, encoding);
  }
}

/** Dominant line ending in decoded text; none defaults to LF. */
export function detectLineEnding(text: string): "LF" | "CRLF" {
  const crlf = text.split("\r\n").length - 1;
  const lf = text.split("\n").length - 1 - crlf;
  return crlf > lf ? "CRLF" : "LF";
}

/** Rewrites every line ending in `text` to `lineEnding`. */
export function applyLineEnding(
  text: string,
  lineEnding: "LF" | "CRLF",
): string {
  const normalized = text.replace(/\r\n/g, "\n");
  return lineEnding === "LF" ? normalized : normalized.replace(/\n/g, "\r\n");
}
