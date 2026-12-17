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
  let decodeErrors = body.length % 4 !== 0;
  let text = "";
  for (let i = 0; i + 4 <= body.length; i += 4) {
    const unit = littleEndian
      ? (body[i] ?? 0) |
        ((body[i + 1] ?? 0) << 8) |
        ((body[i + 2] ?? 0) << 16) |
        ((body[i + 3] ?? 0) << 24)
      : ((body[i] ?? 0) << 24) |
        ((body[i + 1] ?? 0) << 16) |
        ((body[i + 2] ?? 0) << 8) |
        (body[i + 3] ?? 0);
    const codePoint = unit >>> 0;
    if (
      codePoint > 0x10ffff ||
      (codePoint >= 0xd800 && codePoint <= 0xdfff)
    ) {
      text += "�";
      decodeErrors = true;
    } else {
      text += String.fromCodePoint(codePoint);
    }
  }
  if (decodeErrors && body.length % 4 !== 0) text += "�";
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

/* Reverse decode tables for legacy encodings, built lazily by
 * decoding every candidate byte sequence once. First mapping
 * wins, so encoding is the exact inverse of decoding for the
 * characters the table reaches. */
const legacyTables = new Map<string, Map<string, number[]>>();

function legacyTable(label: string): Map<string, number[]> {
  const cached = legacyTables.get(label);
  if (cached) return cached;
  const decoder = new TextDecoder(label, { fatal: true });
  const table = new Map<string, number[]>();
  const add = (bytes: number[]): void => {
    try {
      const text = decoder.decode(new Uint8Array(bytes));
      if (Array.from(text).length === 1 && !table.has(text)) {
        table.set(text, bytes);
      }
    } catch {
      /* Not a valid sequence in this encoding. */
    }
  };
  for (let byte = 0; byte < 256; byte += 1) add([byte]);
  if (label !== "windows-1252" && label !== "windows-1258") {
    for (let lead = 0x81; lead <= 0xfe; lead += 1) {
      for (let trail = 0x40; trail <= 0xfe; trail += 1) {
        if (trail !== 0x7f) add([lead, trail]);
      }
    }
  }
  legacyTables.set(label, table);
  return table;
}

function encodeLegacy(text: string, encoding: Encoding): Uint8Array {
  const label = LEGACY_LABELS[encoding];
  if (!label) throw new Error(`unsupported encoding ${encoding}`);
  const table = legacyTable(label);
  const out: number[] = [];
  for (const char of text) {
    const direct = table.get(char);
    if (direct) {
      out.push(...direct);
      continue;
    }
    /* Windows-1258 stores some Vietnamese vowels as a base byte
     * plus a combining tone byte: compose the base with one
     * modifier, then emit the remaining marks. */
    const parts = Array.from(char.normalize("NFD"));
    let encoded: number[] | null = null;
    if (parts.length > 1) {
      for (let skip = 1; skip < parts.length && !encoded; skip += 1) {
        const base = ((parts[0] ?? "") + (parts[skip] ?? "")).normalize(
          "NFC",
        );
        const baseBytes = table.get(base);
        if (!baseBytes) continue;
        const rest = parts.filter((_, index) => index !== 0 && index !== skip);
        const restBytes = rest.map((part) => table.get(part));
        if (restBytes.every((bytes) => bytes !== undefined)) {
          encoded = [
            ...baseBytes,
            ...restBytes.flatMap((bytes) => bytes ?? []),
          ];
        }
      }
      if (!encoded) {
        const partBytes = parts.map((part) => table.get(part));
        if (partBytes.every((bytes) => bytes !== undefined)) {
          encoded = partBytes.flatMap((bytes) => bytes ?? []);
        }
      }
    }
    if (!encoded) {
      throw new Error(
        `character ${JSON.stringify(char)} cannot be represented in ${encoding}`,
      );
    }
    out.push(...encoded);
  }
  return new Uint8Array(out);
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
      const out = new Uint8Array(2 + text.length * 2);
      out[0] = littleEndian ? 0xff : 0xfe;
      out[1] = littleEndian ? 0xfe : 0xff;
      for (let i = 0; i < text.length; i += 1) {
        const unit = text.charCodeAt(i);
        out[2 + i * 2] = littleEndian ? unit & 0xff : unit >> 8;
        out[3 + i * 2] = littleEndian ? unit >> 8 : unit & 0xff;
      }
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
      chars.forEach((char, index) => {
        const codePoint = char.codePointAt(0) ?? 0;
        const at = 4 + index * 4;
        for (let byte = 0; byte < 4; byte += 1) {
          const shift = littleEndian ? byte * 8 : (3 - byte) * 8;
          out[at + byte] = (codePoint >> shift) & 0xff;
        }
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
