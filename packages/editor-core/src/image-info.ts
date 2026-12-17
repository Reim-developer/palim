/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Deep header inspection for raster images: format identity
 * from magic bytes (never the extension), dimensions, bit
 * depth, color model, ICC profile, EXIF, embedded text/XMP,
 * and the chunk/segment/box structure. One pure parser serves
 * both backends: the preview hands it the picked file's bytes,
 * the desktop backend hands it the base64 payload it already
 * received for the data URL, decoded on demand around header
 * offsets only - image data payloads are skipped by offset
 * arithmetic, never decoded or copied. The parser never
 * throws on hostile input: truncated or corrupt structures
 * are reported as rows, not exceptions. */

export interface ImageInfoRow {
  label: string;
  value: string;
}

export interface ImageInfoSection {
  title: string;
  rows: ImageInfoRow[];
}

export interface ImageInfo {
  /** Format name detected from magic bytes, e.g. "PNG". */
  format: string;
  width: number | null;
  height: number | null;
  sections: ImageInfoSection[];
}

/** Random access over image bytes without materializing them. */
interface Reader {
  readonly length: number;
  /** Up to `count` bytes at `offset`; fewer at end of input. */
  bytes(offset: number, count: number): Uint8Array;
}

function byteReader(data: Uint8Array): Reader {
  return {
    length: data.length,
    bytes: (offset, count) =>
      data.subarray(
        Math.max(0, offset),
        Math.min(data.length, Math.max(0, offset) + count),
      ),
  };
}

const BASE64_VALUES: Readonly<Record<string, number>> = Object.fromEntries(
  [..."ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"].map(
    (char, index) => [char, index],
  ),
);

/** Reader over a base64 payload: decodes only the 4-character
 * groups a header read touches, so inspecting a 64 MiB image
 * never builds its decoded copy a second time. */
function base64Reader(payload: string): Reader {
  const padding = payload.endsWith("==") ? 2 : payload.endsWith("=") ? 1 : 0;
  const length = Math.max(0, (payload.length / 4) * 3 - padding);
  return {
    length,
    bytes(offset, count) {
      const start = Math.max(0, offset);
      const end = Math.min(length, start + count);
      if (end <= start) return new Uint8Array(0);
      const out = new Uint8Array(end - start);
      for (let at = start; at < end; at += 1) {
        const group = Math.floor(at / 3) * 4;
        const chars = payload.slice(group, group + 4);
        const values = [...chars].map((char) => BASE64_VALUES[char] ?? 0);
        const triple =
          ((values[0] ?? 0) << 18) |
          ((values[1] ?? 0) << 12) |
          ((values[2] ?? 0) << 6) |
          (values[3] ?? 0);
        out[at - start] = (triple >> (16 - 8 * (at % 3))) & 0xff;
      }
      return out;
    },
  };
}

/* ---- scalar helpers over a Reader ---- */

function u8(r: Reader, at: number): number {
  return r.bytes(at, 1)[0] ?? 0;
}
function u16le(r: Reader, at: number): number {
  const b = r.bytes(at, 2);
  return (b[0] ?? 0) | ((b[1] ?? 0) << 8);
}
function u16be(r: Reader, at: number): number {
  const b = r.bytes(at, 2);
  return ((b[0] ?? 0) << 8) | (b[1] ?? 0);
}
function u24le(r: Reader, at: number): number {
  const b = r.bytes(at, 3);
  return (b[0] ?? 0) | ((b[1] ?? 0) << 8) | ((b[2] ?? 0) << 16);
}
function u32le(r: Reader, at: number): number {
  const b = r.bytes(at, 4);
  return (
    ((b[0] ?? 0) |
      ((b[1] ?? 0) << 8) |
      ((b[2] ?? 0) << 16) |
      ((b[3] ?? 0) << 24)) >>>
    0
  );
}
function u32be(r: Reader, at: number): number {
  const b = r.bytes(at, 4);
  return (
    (((b[0] ?? 0) << 24) |
      ((b[1] ?? 0) << 16) |
      ((b[2] ?? 0) << 8) |
      (b[3] ?? 0)) >>>
    0
  );
}
function i32le(r: Reader, at: number): number {
  return u32le(r, at) | 0;
}
function ascii(r: Reader, at: number, count: number): string {
  return [...r.bytes(at, count)]
    .map((byte) => String.fromCharCode(byte))
    .join("");
}
function latin1(bytes: Uint8Array): string {
  return [...bytes].map((byte) => String.fromCharCode(byte)).join("");
}
function utf8(bytes: Uint8Array): string {
  return new TextDecoder("utf-8", { fatal: false }).decode(bytes);
}

export function formatImageBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / 1024 / 1024).toFixed(2)} MiB`;
}

function gcd(a: number, b: number): number {
  return b === 0 ? a : gcd(b, a % b);
}

function aspectRatio(width: number, height: number): string {
  const divisor = gcd(width, height) || 1;
  const w = width / divisor;
  const h = height / divisor;
  if (w <= 32 && h <= 32) return `${w}:${h}`;
  return `${(width / height).toFixed(3)}:1`;
}

/** Accumulates sections; empty sections are dropped at the end
 * so the panel never shows a heading with nothing under it. */
class Sections {
  #order: string[] = [];
  #map = new Map<string, ImageInfoRow[]>();

  add(title: string, label: string, value: string): void {
    let rows = this.#map.get(title);
    if (!rows) {
      rows = [];
      this.#map.set(title, rows);
      this.#order.push(title);
    }
    rows.push({ label, value });
  }

  build(): ImageInfoSection[] {
    return this.#order
      .map((title) => ({ title, rows: this.#map.get(title) ?? [] }))
      .filter((section) => section.rows.length > 0);
  }
}

/** Structure entries aggregated by name: "IDAT x12" with the
 * summed payload size, in first-seen order, capped so a file
 * with thousands of segments cannot flood the panel. */
class Structure {
  #order: string[] = [];
  #map = new Map<string, { count: number; bytes: number; note: string }>();

  add(name: string, bytes: number, note = ""): void {
    const entry = this.#map.get(name);
    if (entry) {
      entry.count += 1;
      entry.bytes += bytes;
      if (!entry.note && note) entry.note = note;
    } else {
      this.#map.set(name, { count: 1, bytes, note });
      this.#order.push(name);
    }
  }

  emit(sections: Sections, title: string): void {
    const cap = 40;
    for (const name of this.#order.slice(0, cap)) {
      const entry = this.#map.get(name);
      if (!entry) continue;
      const count = entry.count > 1 ? ` x${entry.count}` : "";
      const note = entry.note ? ` - ${entry.note}` : "";
      sections.add(
        title,
        `${name}${count}`,
        `${formatImageBytes(entry.bytes)}${note}`,
      );
    }
    if (this.#order.length > cap) {
      sections.add(
        title,
        "More",
        `${this.#order.length - cap} further entry kinds not shown`,
      );
    }
  }
}

/** Inflate a zlib stream (PNG iCCP/zTXt) when the platform
 * offers DecompressionStream; null when it does not or the
 * stream is corrupt - the caller reports the compressed size
 * instead of guessing at the contents. */
async function inflateZlib(bytes: Uint8Array): Promise<Uint8Array | null> {
  if (typeof DecompressionStream === "undefined") return null;
  try {
    const stream = new Blob([bytes as BlobPart])
      .stream()
      .pipeThrough(new DecompressionStream("deflate"));
    return new Uint8Array(await new Response(stream).arrayBuffer());
  } catch {
    return null;
  }
}

const CRC_TABLE: Uint32Array = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array, seed = 0xffffffff): number {
  let crc = seed;
  for (const byte of bytes) {
    crc = (CRC_TABLE[(crc ^ byte) & 0xff] ?? 0) ^ (crc >>> 8);
  }
  return crc;
}

/* ---- ICC profile ---- */

const ICC_CLASSES: Readonly<Record<string, string>> = {
  mntr: "Display",
  scnr: "Input",
  prtr: "Output",
  link: "Device link",
  spac: "Color space conversion",
  abst: "Abstract",
  nmcl: "Named color",
};
const ICC_INTENTS = ["Perceptual", "Relative colorimetric", "Saturation", "Absolute colorimetric"];

/** Description text from an ICC 'desc' or 'mluc' tag payload. */
function iccDescription(data: Uint8Array): string | null {
  const r = byteReader(data);
  const type = ascii(r, 0, 4);
  if (type === "desc") {
    const count = u32be(r, 8);
    if (count > 1 && count <= data.length) {
      const text = latin1(data.subarray(12, 12 + count - 1)).trim();
      if (text) return text;
    }
  }
  if (type === "mluc") {
    const records = u32be(r, 8);
    if (records >= 1) {
      /* Record: language(2), country(2), length, offset. */
      const length = u32be(r, 20);
      const offset = u32be(r, 24);
      if (length > 0 && offset + length <= data.length) {
        const units: number[] = [];
        for (let at = offset; at + 1 < offset + length; at += 2) {
          units.push(u16be(r, at));
        }
        const text = String.fromCharCode(...units).trim();
        if (text) return text;
      }
    }
  }
  return null;
}

/** Rows describing an embedded ICC profile. `name` is the
 * container's own profile name when it carries one (PNG iCCP);
 * the profile's internal description wins when present. */
function describeIcc(
  sections: Sections,
  profile: Uint8Array,
  containerName: string | null,
): void {
  const r = byteReader(profile);
  if (profile.length < 132 || ascii(r, 36, 4) !== "acsp") {
    sections.add("Color", "ICC profile", `${formatImageBytes(profile.length)} (unrecognized header)`);
    return;
  }
  let description: string | null = null;
  let copyright: string | null = null;
  const tags = u32be(r, 128);
  for (let i = 0; i < Math.min(tags, 256); i += 1) {
    const at = 132 + i * 12;
    const signature = ascii(r, at, 4);
    const offset = u32be(r, at + 4);
    const size = u32be(r, at + 8);
    if (offset + size > profile.length || size === 0) continue;
    const payload = profile.subarray(offset, offset + size);
    if (signature === "desc") description = iccDescription(payload);
    if (signature === "cprt") copyright = iccDescription(payload);
  }
  const version = `${u8(r, 8)}.${u8(r, 9) >> 4}`;
  const profileClass = ascii(r, 12, 4);
  const space = ascii(r, 16, 4).trim();
  const intent = ICC_INTENTS[u32be(r, 64)] ?? `Intent ${u32be(r, 64)}`;
  sections.add(
    "Color",
    "ICC profile",
    description ?? containerName ?? "Embedded (unnamed)",
  );
  sections.add(
    "Color",
    "ICC details",
    `${ICC_CLASSES[profileClass] ?? profileClass} class, ${space}, ICC v${version}, ${intent.toLowerCase()} intent, ${formatImageBytes(profile.length)}`,
  );
  if (copyright) sections.add("Color", "ICC copyright", copyright);
}

/* ---- EXIF (TIFF) ---- */

type ExifValue =
  | { kind: "ascii"; text: string }
  | { kind: "numbers"; values: number[] }
  | { kind: "rationals"; values: [number, number][] };

const EXIF_TYPE_SIZES: Readonly<Record<number, number>> = {
  1: 1, 2: 1, 3: 2, 4: 4, 5: 8, 7: 1, 9: 4, 10: 8,
};

/** Parse a TIFF block (JPEG APP1 payload after "Exif\0\0", PNG
 * eXIf chunk, WebP EXIF chunk) into EXIF section rows. */
function describeExif(sections: Sections, tiff: Uint8Array): void {
  const r = byteReader(tiff);
  const order = ascii(r, 0, 2);
  if ((order !== "II" && order !== "MM") || tiff.length < 8) {
    sections.add("EXIF", "EXIF block", `${formatImageBytes(tiff.length)} (unrecognized TIFF header)`);
    return;
  }
  const le = order === "II";
  const u16 = (at: number) => (le ? u16le(r, at) : u16be(r, at));
  const u32 = (at: number) => (le ? u32le(r, at) : u32be(r, at));
  if (u16(2) !== 42) {
    sections.add("EXIF", "EXIF block", `${formatImageBytes(tiff.length)} (bad TIFF magic)`);
    return;
  }

  const readValue = (type: number, count: number, fieldAt: number): ExifValue | null => {
    const size = (EXIF_TYPE_SIZES[type] ?? 0) * count;
    if (size === 0 || count > 100_000) return null;
    const at = size <= 4 ? fieldAt : u32(fieldAt);
    if (at + size > tiff.length) return null;
    if (type === 2) {
      return { kind: "ascii", text: latin1(tiff.subarray(at, at + count)).replace(/\0+$/, "").trim() };
    }
    if (type === 5 || type === 10) {
      const values: [number, number][] = [];
      for (let i = 0; i < count; i += 1) {
        const num = type === 10 ? u32(at + i * 8) | 0 : u32(at + i * 8);
        const den = type === 10 ? u32(at + i * 8 + 4) | 0 : u32(at + i * 8 + 4);
        values.push([num, den]);
      }
      return { kind: "rationals", values };
    }
    const values: number[] = [];
    for (let i = 0; i < count; i += 1) {
      if (type === 3) values.push(u16(at + i * 2));
      else if (type === 4) values.push(u32(at + i * 4));
      else if (type === 9) values.push(u32(at + i * 4) | 0);
      else values.push(u8(r, at + i));
    }
    return { kind: "numbers", values };
  };

  const tags = new Map<number, ExifValue>();
  const gpsTags = new Map<number, ExifValue>();
  const walkIfd = (offset: number, into: Map<number, ExifValue>, depth: number): void => {
    if (depth > 4 || offset + 2 > tiff.length || offset === 0) return;
    const count = Math.min(u16(offset), 512);
    for (let i = 0; i < count; i += 1) {
      const at = offset + 2 + i * 12;
      if (at + 12 > tiff.length) return;
      const tag = u16(at);
      const value = readValue(u16(at + 2), u32(at + 4), at + 8);
      if (!value) continue;
      if (tag === 0x8769 && value.kind === "numbers") {
        walkIfd(value.values[0] ?? 0, tags, depth + 1);
      } else if (tag === 0x8825 && value.kind === "numbers") {
        walkIfd(value.values[0] ?? 0, gpsTags, depth + 1);
      } else if (!into.has(tag)) {
        into.set(tag, value);
      }
    }
  };
  walkIfd(u32(4), tags, 0);

  const text = (tag: number): string | null => {
    const value = tags.get(tag);
    return value?.kind === "ascii" && value.text ? value.text : null;
  };
  const number = (tag: number): number | null => {
    const value = tags.get(tag);
    return value?.kind === "numbers" ? (value.values[0] ?? null) : null;
  };
  const rational = (tag: number): number | null => {
    const value = tags.get(tag);
    if (value?.kind !== "rationals") return null;
    const pair = value.values[0];
    return pair && pair[1] !== 0 ? pair[0] / pair[1] : null;
  };
  const trim = (value: number, digits = 2): string =>
    String(Number(value.toFixed(digits)));

  const make = text(0x010f);
  const model = text(0x0110);
  if (make || model) {
    /* Model often repeats the make ("Canon EOS R5"); state
     * the make once, whichever field carries it. */
    const camera =
      make && model
        ? model.startsWith(make)
          ? model
          : `${make} ${model}`
        : (make ?? model ?? "");
    sections.add("EXIF", "Camera", camera);
  }
  const lens = text(0xa434);
  if (lens) sections.add("EXIF", "Lens", lens);
  const taken = text(0x9003) ?? text(0x0132);
  if (taken) sections.add("EXIF", "Date taken", taken);
  const exposure = rational(0x829a);
  if (exposure !== null && exposure > 0) {
    sections.add(
      "EXIF",
      "Exposure",
      exposure < 1 ? `1/${Math.round(1 / exposure)} s` : `${trim(exposure)} s`,
    );
  }
  const fNumber = rational(0x829d);
  if (fNumber !== null && fNumber > 0) {
    sections.add("EXIF", "Aperture", `f/${trim(fNumber, 1)}`);
  }
  const iso = number(0x8827);
  if (iso !== null) sections.add("EXIF", "ISO", String(iso));
  const focal = rational(0x920a);
  if (focal !== null && focal > 0) {
    const equivalent = number(0xa405);
    sections.add(
      "EXIF",
      "Focal length",
      equivalent ? `${trim(focal, 0)} mm (${equivalent} mm equiv.)` : `${trim(focal, 0)} mm`,
    );
  }
  const bias = rational(0x9204);
  if (bias !== null && bias !== 0) {
    sections.add("EXIF", "Exposure bias", `${bias > 0 ? "+" : ""}${trim(bias, 1)} EV`);
  }
  const flash = number(0x9209);
  if (flash !== null) {
    sections.add("EXIF", "Flash", flash & 1 ? "Fired" : "Did not fire");
  }
  const orientation = number(0x0112);
  if (orientation !== null && orientation !== 1) {
    const names: Readonly<Record<number, string>> = {
      2: "Mirrored horizontally", 3: "Rotated 180", 4: "Mirrored vertically",
      5: "Mirrored + rotated 270 CW", 6: "Rotated 90 CW",
      7: "Mirrored + rotated 90 CW", 8: "Rotated 270 CW",
    };
    sections.add("EXIF", "Orientation", `${names[orientation] ?? orientation} (stored pixels differ from display)`);
  }
  const software = text(0x0131);
  if (software) sections.add("EXIF", "Software", software);
  const artist = text(0x013b);
  if (artist) sections.add("EXIF", "Artist", artist);
  const copyright = text(0x8298);
  if (copyright) sections.add("EXIF", "Copyright", copyright);

  const gpsText = (tag: number): string | null => {
    const value = gpsTags.get(tag);
    return value?.kind === "ascii" && value.text ? value.text : null;
  };
  const gpsCoord = (tag: number): number | null => {
    const value = gpsTags.get(tag);
    if (value?.kind !== "rationals" || value.values.length < 3) return null;
    const parts = value.values.map(([num, den]) => (den === 0 ? 0 : num / den));
    return (parts[0] ?? 0) + (parts[1] ?? 0) / 60 + (parts[2] ?? 0) / 3600;
  };
  const latitude = gpsCoord(2);
  const longitude = gpsCoord(4);
  if (latitude !== null && longitude !== null) {
    const lat = latitude * (gpsText(1) === "S" ? -1 : 1);
    const lon = longitude * (gpsText(3) === "W" ? -1 : 1);
    sections.add("EXIF", "GPS", `${lat.toFixed(6)}, ${lon.toFixed(6)}`);
  }
}

/* ---- per-format header walks ---- */

interface HeaderFacts {
  format: string;
  mime: string;
  width: number | null;
  height: number | null;
}

const PNG_COLOR_TYPES: Readonly<Record<number, string>> = {
  0: "Grayscale", 2: "RGB", 3: "Palette", 4: "Grayscale + alpha", 6: "RGBA",
};

async function describePng(r: Reader, sections: Sections): Promise<HeaderFacts> {
  const structure = new Structure();
  let width: number | null = null;
  let height: number | null = null;
  let animated = false;
  let crcChecked = 0;
  let crcBad = 0;
  let at = 8;
  let truncated = false;
  while (at + 8 <= r.length) {
    const size = u32be(r, at);
    const type = ascii(r, at + 4, 4);
    const dataAt = at + 8;
    if (dataAt + size + 4 > r.length) {
      truncated = true;
      structure.add(type, Math.max(0, r.length - dataAt), "truncated");
      break;
    }
    structure.add(type, size);
    /* CRC over type+data for every chunk except IDAT: image
     * data is the bulk of the file and skipping it keeps the
     * check O(header), which is what this panel inspects. */
    if (type !== "IDAT" && size <= 16 * 1024 * 1024) {
      const crc = crc32(r.bytes(dataAt, size), crc32(r.bytes(at + 4, 4))) ^ 0xffffffff;
      crcChecked += 1;
      if ((crc >>> 0) !== u32be(r, dataAt + size)) crcBad += 1;
    }
    if (type === "IHDR" && size >= 13) {
      width = u32be(r, dataAt);
      height = u32be(r, dataAt + 4);
      const depth = u8(r, dataAt + 8);
      const colorType = u8(r, dataAt + 9);
      sections.add("Header", "Bit depth", `${depth} bits per channel`);
      sections.add("Header", "Color model", PNG_COLOR_TYPES[colorType] ?? `Type ${colorType}`);
      sections.add("Header", "Interlace", u8(r, dataAt + 12) === 1 ? "Adam7" : "None");
    } else if (type === "acTL" && size >= 8) {
      animated = true;
      const frames = u32be(r, dataAt);
      const plays = u32be(r, dataAt + 4);
      sections.add("Header", "Animation", `APNG, ${frames} frames, ${plays === 0 ? "loops forever" : `${plays} plays`}`);
    } else if (type === "PLTE") {
      sections.add("Header", "Palette", `${Math.floor(size / 3)} entries`);
    } else if (type === "tRNS") {
      sections.add("Header", "Transparency", "tRNS chunk");
    } else if (type === "gAMA" && size >= 4) {
      sections.add("Color", "Gamma", (u32be(r, dataAt) / 100000).toFixed(3).replace(/0+$/, "").replace(/\.$/, ""));
    } else if (type === "sRGB" && size >= 1) {
      const intents = ["Perceptual", "Relative colorimetric", "Saturation", "Absolute colorimetric"];
      sections.add("Color", "sRGB chunk", `${intents[u8(r, dataAt)] ?? ""} rendering intent`);
    } else if (type === "cHRM" && size >= 32) {
      const point = (index: number) =>
        `${(u32be(r, dataAt + index * 8) / 100000).toFixed(4)}, ${(u32be(r, dataAt + index * 8 + 4) / 100000).toFixed(4)}`;
      sections.add("Color", "Chromaticities", `white ${point(0)}; R ${point(1)}; G ${point(2)}; B ${point(3)}`);
    } else if (type === "iCCP" && size >= 2) {
      const raw = r.bytes(dataAt, size);
      const nul = raw.indexOf(0);
      const name = nul > 0 ? latin1(raw.subarray(0, nul)) : null;
      const compressed = raw.subarray(nul + 2);
      const profile = await inflateZlib(compressed);
      if (profile) describeIcc(sections, profile, name);
      else sections.add("Color", "ICC profile", `${name ?? "Embedded"}, ${formatImageBytes(compressed.length)} compressed`);
    } else if (type === "pHYs" && size >= 9 && u8(r, dataAt + 8) === 1) {
      const dpiX = Math.round(u32be(r, dataAt) * 0.0254);
      const dpiY = Math.round(u32be(r, dataAt + 4) * 0.0254);
      sections.add("Header", "Resolution", dpiX === dpiY ? `${dpiX} DPI` : `${dpiX} x ${dpiY} DPI`);
    } else if (type === "tEXt" || type === "iTXt" || type === "zTXt") {
      const raw = r.bytes(dataAt, Math.min(size, 64 * 1024));
      const nul = raw.indexOf(0);
      if (nul > 0) {
        const keyword = latin1(raw.subarray(0, nul));
        let value: string | null = null;
        if (type === "tEXt") value = latin1(raw.subarray(nul + 1));
        else if (type === "zTXt") {
          const inflated = await inflateZlib(raw.subarray(nul + 2));
          value = inflated ? latin1(inflated) : null;
        } else {
          /* iTXt: keyword, compression flag/method, language,
           * translated keyword, then UTF-8 text. */
          let cursor = nul + 3;
          const langEnd = raw.indexOf(0, cursor);
          cursor = langEnd < 0 ? raw.length : langEnd + 1;
          const translatedEnd = raw.indexOf(0, cursor);
          cursor = translatedEnd < 0 ? raw.length : translatedEnd + 1;
          value = u8(r, dataAt + nul + 1) === 1 ? null : utf8(raw.subarray(cursor));
        }
        if (value !== null) {
          const shown = value.length > 200 ? `${value.slice(0, 200)}...` : value;
          sections.add("Metadata", keyword, shown);
        } else {
          sections.add("Metadata", keyword, `${formatImageBytes(size)} (compressed)`);
        }
      }
    } else if (type === "eXIf") {
      describeExif(sections, r.bytes(dataAt, size));
    } else if (type === "tIME" && size >= 7) {
      const pad = (n: number) => String(n).padStart(2, "0");
      sections.add(
        "Metadata",
        "Modified",
        `${u16be(r, dataAt)}-${pad(u8(r, dataAt + 2))}-${pad(u8(r, dataAt + 3))} ${pad(u8(r, dataAt + 4))}:${pad(u8(r, dataAt + 5))}:${pad(u8(r, dataAt + 6))} UTC`,
      );
    }
    at = dataAt + size + 4;
    if (type === "IEND") break;
  }
  if (crcChecked > 0) {
    sections.add(
      "Header",
      "Chunk CRCs",
      crcBad === 0
        ? `Valid (${crcChecked} checked, IDAT skipped)`
        : `${crcBad} of ${crcChecked} invalid (IDAT skipped)`,
    );
  }
  if (truncated) sections.add("Header", "Integrity", "File ends inside a chunk");
  structure.emit(sections, "Structure");
  return { format: animated ? "PNG (APNG)" : "PNG", mime: "image/png", width, height };
}

const JPEG_SOF: Readonly<Record<number, string>> = {
  0xc0: "Baseline DCT", 0xc1: "Extended sequential DCT", 0xc2: "Progressive DCT",
  0xc3: "Lossless", 0xc5: "Differential sequential", 0xc6: "Differential progressive",
  0xc7: "Differential lossless", 0xc9: "Arithmetic sequential", 0xca: "Arithmetic progressive",
  0xcb: "Arithmetic lossless", 0xcd: "Differential arithmetic sequential",
  0xce: "Differential arithmetic progressive", 0xcf: "Differential arithmetic lossless",
};
const JPEG_MARKERS: Readonly<Record<number, string>> = {
  0xc4: "DHT", 0xcc: "DAC", 0xdb: "DQT", 0xdd: "DRI", 0xda: "SOS",
  0xdc: "DNL", 0xde: "DHP", 0xdf: "EXP", 0xfe: "COM",
};

function describeJpeg(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  let width: number | null = null;
  let height: number | null = null;
  const iccParts = new Map<number, Uint8Array>();
  let iccTotal = 0;
  let at = 2;
  let scanBytes: number | null = null;
  while (at + 4 <= r.length) {
    if (u8(r, at) !== 0xff) break;
    let markerAt = at + 1;
    while (markerAt < r.length && u8(r, markerAt) === 0xff) markerAt += 1;
    const marker = u8(r, markerAt);
    if (marker === 0xd9) {
      structure.add("EOI", 0);
      break;
    }
    if (marker >= 0xd0 && marker <= 0xd7) {
      at = markerAt + 1;
      continue;
    }
    const size = u16be(r, markerAt + 1);
    if (size < 2 || markerAt + 1 + size > r.length) {
      sections.add("Header", "Integrity", "File ends inside a segment");
      break;
    }
    const dataAt = markerAt + 3;
    const dataSize = size - 2;
    const name =
      marker >= 0xe0 && marker <= 0xef
        ? `APP${marker - 0xe0}`
        : (JPEG_SOF[marker] ? `SOF${marker - 0xc0}` : (JPEG_MARKERS[marker] ?? `FF${marker.toString(16).toUpperCase()}`));
    structure.add(name, size + 2);
    if (JPEG_SOF[marker] && dataSize >= 6) {
      const precision = u8(r, dataAt);
      height = u16be(r, dataAt + 1);
      width = u16be(r, dataAt + 3);
      const components = u8(r, dataAt + 5);
      sections.add("Header", "Encoding", JPEG_SOF[marker] ?? "");
      sections.add("Header", "Bit depth", `${precision} bits per channel`);
      const sampling: string[] = [];
      for (let i = 0; i < components && dataAt + 6 + i * 3 + 2 < dataAt + dataSize; i += 1) {
        const id = u8(r, dataAt + 6 + i * 3);
        const factors = u8(r, dataAt + 7 + i * 3);
        sampling.push(`${id}:${factors >> 4}x${factors & 0x0f}`);
      }
      const models: Readonly<Record<number, string>> = {
        1: "Grayscale", 3: "YCbCr (or RGB)", 4: "CMYK / YCCK",
      };
      sections.add(
        "Header",
        "Color model",
        `${models[components] ?? `${components} components`}, sampling ${sampling.join(" ")}`,
      );
    } else if (marker === 0xe0 && ascii(r, dataAt, 5) === "JFIF\0" && dataSize >= 12) {
      const units = u8(r, dataAt + 7);
      const densityX = u16be(r, dataAt + 8);
      const densityY = u16be(r, dataAt + 10);
      sections.add("Header", "JFIF", `Version ${u8(r, dataAt + 5)}.${String(u8(r, dataAt + 6)).padStart(2, "0")}`);
      if (units === 1 || units === 2) {
        const factor = units === 2 ? 2.54 : 1;
        sections.add("Header", "Resolution", `${Math.round(densityX * factor)} x ${Math.round(densityY * factor)} DPI`);
      }
    } else if (marker === 0xe1 && ascii(r, dataAt, 6) === "Exif\0\0") {
      describeExif(sections, r.bytes(dataAt + 6, dataSize - 6));
    } else if (marker === 0xe1 && ascii(r, dataAt, 29).startsWith("http://ns.adobe.com/xap/1.0/")) {
      sections.add("Metadata", "XMP packet", formatImageBytes(dataSize - 29));
    } else if (marker === 0xe2 && ascii(r, dataAt, 12) === "ICC_PROFILE\0" && dataSize >= 14) {
      iccParts.set(u8(r, dataAt + 12), r.bytes(dataAt + 14, dataSize - 14));
      iccTotal = u8(r, dataAt + 13);
    } else if (marker === 0xee && ascii(r, dataAt, 5) === "Adobe" && dataSize >= 12) {
      const transforms = ["CMYK", "YCbCr", "YCCK"];
      sections.add("Header", "Adobe transform", transforms[u8(r, dataAt + 11)] ?? String(u8(r, dataAt + 11)));
    } else if (marker === 0xfe) {
      const comment = latin1(r.bytes(dataAt, Math.min(dataSize, 512))).trim();
      if (comment) sections.add("Metadata", "Comment", comment);
    } else if (marker === 0xdd && dataSize >= 2) {
      sections.add("Header", "Restart interval", `${u16be(r, dataAt)} MCUs`);
    }
    at = markerAt + 1 + size;
    if (marker === 0xda) {
      scanBytes = r.length - at;
      break;
    }
  }
  if (iccParts.size > 0) {
    const ordered = [...iccParts.entries()].sort((a, b) => a[0] - b[0]);
    const total = ordered.reduce((sum, [, part]) => sum + part.length, 0);
    const profile = new Uint8Array(total);
    let cursor = 0;
    for (const [, part] of ordered) {
      profile.set(part, cursor);
      cursor += part.length;
    }
    if (iccTotal > 0 && iccParts.size < iccTotal) {
      sections.add("Color", "ICC profile", `Incomplete (${iccParts.size} of ${iccTotal} segments)`);
    } else {
      describeIcc(sections, profile, null);
    }
  }
  if (scanBytes !== null) {
    structure.add("Scan data", scanBytes, "entropy-coded");
    const tail = r.bytes(r.length - 2, 2);
    if (!(tail[0] === 0xff && tail[1] === 0xd9)) {
      sections.add("Header", "Integrity", "No EOI marker at end of file");
    }
  }
  structure.emit(sections, "Structure");
  return { format: "JPEG", mime: "image/jpeg", width, height };
}

function describeGif(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  const version = ascii(r, 3, 3);
  const width = u16le(r, 6);
  const height = u16le(r, 8);
  const packed = u8(r, 10);
  sections.add("Header", "Version", `GIF${version}`);
  sections.add("Header", "Bit depth", `${(packed >> 4 & 0x07) + 1} bits per channel`);
  let at = 13;
  if (packed & 0x80) {
    const entries = 2 ** ((packed & 0x07) + 1);
    sections.add("Header", "Global palette", `${entries} entries`);
    structure.add("Global color table", entries * 3);
    at += entries * 3;
  }
  let frames = 0;
  let totalDelay = 0;
  let loop: number | null = null;
  let transparent = false;
  const skipSubBlocks = (from: number): number => {
    let cursor = from;
    while (cursor < r.length) {
      const size = u8(r, cursor);
      cursor += 1;
      if (size === 0) break;
      cursor += size;
    }
    return cursor;
  };
  while (at < r.length) {
    const introducer = u8(r, at);
    if (introducer === 0x3b) {
      structure.add("Trailer", 1);
      break;
    }
    if (introducer === 0x2c) {
      frames += 1;
      const framePacked = u8(r, at + 9);
      let cursor = at + 10;
      if (framePacked & 0x80) cursor += 3 * 2 ** ((framePacked & 0x07) + 1);
      cursor += 1; /* LZW minimum code size */
      const end = skipSubBlocks(cursor);
      structure.add("Image descriptor", end - at, framePacked & 0x40 ? "interlaced" : "");
      at = end;
    } else if (introducer === 0x21) {
      const label = u8(r, at + 1);
      if (label === 0xf9) {
        const gcePacked = u8(r, at + 3);
        totalDelay += u16le(r, at + 4);
        if (gcePacked & 1) transparent = true;
        structure.add("Graphic control", 8);
        at += 8;
      } else if (label === 0xff) {
        const app = ascii(r, at + 3, 11);
        const end = skipSubBlocks(at + 14);
        if (app.startsWith("NETSCAPE")) {
          const subAt = at + 14;
          if (u8(r, subAt) >= 3 && u8(r, subAt + 1) === 1) loop = u16le(r, subAt + 2);
        }
        structure.add(`Application (${app.trim()})`, end - at);
        at = end;
      } else if (label === 0xfe) {
        const end = skipSubBlocks(at + 2);
        let text = "";
        let cursor = at + 2;
        while (cursor < end && u8(r, cursor) !== 0) {
          text += latin1(r.bytes(cursor + 1, u8(r, cursor)));
          cursor += 1 + u8(r, cursor);
        }
        if (text.trim()) sections.add("Metadata", "Comment", text.trim().slice(0, 200));
        structure.add("Comment", end - at);
        at = end;
      } else {
        const end = skipSubBlocks(at + 2);
        structure.add(`Extension 0x${label.toString(16).toUpperCase()}`, end - at);
        at = end;
      }
    } else {
      sections.add("Header", "Integrity", `Unknown block 0x${introducer.toString(16)} at offset ${at}`);
      break;
    }
  }
  sections.add("Header", "Frames", String(frames));
  if (frames > 1) {
    sections.add(
      "Header",
      "Animation",
      `${(totalDelay / 100).toFixed(2)} s per loop, ${loop === 0 ? "loops forever" : loop !== null ? `${loop} loops` : "plays once"}`,
    );
  }
  if (transparent) sections.add("Header", "Transparency", "Transparent color index");
  structure.emit(sections, "Structure");
  return { format: "GIF", mime: "image/gif", width, height };
}

function describeWebp(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  let width: number | null = null;
  let height: number | null = null;
  let frames = 0;
  let at = 12;
  while (at + 8 <= r.length) {
    const type = ascii(r, at, 4);
    const size = u32le(r, at + 4);
    const dataAt = at + 8;
    if (dataAt + size > r.length) {
      sections.add("Header", "Integrity", `Chunk ${type.trim()} extends past end of file`);
      structure.add(type.trim(), Math.max(0, r.length - dataAt), "truncated");
      break;
    }
    structure.add(type.trim(), size);
    if (type === "VP8X" && size >= 10) {
      const flags = u8(r, dataAt);
      width = u24le(r, dataAt + 4) + 1;
      height = u24le(r, dataAt + 7) + 1;
      const features = [
        flags & 0x20 ? "ICC" : "",
        flags & 0x10 ? "alpha" : "",
        flags & 0x08 ? "EXIF" : "",
        flags & 0x04 ? "XMP" : "",
        flags & 0x02 ? "animation" : "",
      ].filter(Boolean);
      sections.add("Header", "Container", `Extended (VP8X)${features.length ? `, ${features.join(", ")}` : ""}`);
    } else if (type === "VP8 " && size >= 10) {
      width = u16le(r, dataAt + 6) & 0x3fff;
      height = u16le(r, dataAt + 8) & 0x3fff;
      sections.add("Header", "Encoding", "Lossy (VP8)");
      sections.add("Header", "Bit depth", "8 bits per channel");
      sections.add("Header", "Color model", "YCbCr 4:2:0");
    } else if (type === "VP8L" && size >= 5) {
      const bits = u32le(r, dataAt + 1);
      width = (bits & 0x3fff) + 1;
      height = ((bits >> 14) & 0x3fff) + 1;
      sections.add("Header", "Encoding", "Lossless (VP8L)");
      sections.add("Header", "Bit depth", "8 bits per channel");
      sections.add("Header", "Color model", (bits >> 28) & 1 ? "RGBA" : "RGB");
    } else if (type === "ANIM" && size >= 6) {
      const loops = u16le(r, dataAt + 4);
      sections.add("Header", "Animation loop", loops === 0 ? "Loops forever" : `${loops} loops`);
    } else if (type === "ANMF") {
      frames += 1;
    } else if (type === "ICCP") {
      describeIcc(sections, r.bytes(dataAt, size), null);
    } else if (type === "EXIF") {
      describeExif(sections, r.bytes(dataAt, size));
    } else if (type === "XMP ") {
      sections.add("Metadata", "XMP packet", formatImageBytes(size));
    }
    at = dataAt + size + (size % 2);
  }
  if (frames > 0) sections.add("Header", "Frames", String(frames));
  structure.emit(sections, "Structure");
  return { format: "WebP", mime: "image/webp", width, height };
}

const BMP_COMPRESSION: Readonly<Record<number, string>> = {
  0: "None (RGB)", 1: "RLE8", 2: "RLE4", 3: "Bit fields", 4: "JPEG", 5: "PNG",
};

function describeBmp(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  const dataOffset = u32le(r, 10);
  const dibSize = u32le(r, 14);
  structure.add("File header", 14);
  structure.add("DIB header", dibSize);
  let width: number | null = null;
  let height: number | null = null;
  if (dibSize === 12) {
    width = u16le(r, 18);
    height = u16le(r, 20);
    sections.add("Header", "DIB variant", "BITMAPCOREHEADER");
    sections.add("Header", "Bit depth", `${u16le(r, 24)} bits per pixel`);
  } else if (dibSize >= 40) {
    width = i32le(r, 18);
    const rawHeight = i32le(r, 22);
    height = Math.abs(rawHeight);
    const variants: Readonly<Record<number, string>> = {
      40: "BITMAPINFOHEADER", 52: "BITMAPV2INFOHEADER", 56: "BITMAPV3INFOHEADER",
      108: "BITMAPV4HEADER", 124: "BITMAPV5HEADER",
    };
    sections.add("Header", "DIB variant", variants[dibSize] ?? `${dibSize}-byte header`);
    sections.add("Header", "Row order", rawHeight < 0 ? "Top-down" : "Bottom-up");
    sections.add("Header", "Bit depth", `${u16le(r, 28)} bits per pixel`);
    const compression = u32le(r, 30);
    sections.add("Header", "Compression", BMP_COMPRESSION[compression] ?? `Code ${compression}`);
    const colors = u32le(r, 46);
    if (colors > 0) sections.add("Header", "Palette", `${colors} entries`);
    const ppmX = i32le(r, 38);
    const ppmY = i32le(r, 42);
    if (ppmX > 0 && ppmY > 0) {
      sections.add("Header", "Resolution", `${Math.round(ppmX * 0.0254)} x ${Math.round(ppmY * 0.0254)} DPI`);
    }
    if (dibSize >= 108) {
      const colorSpace = ascii(r, 70, 4);
      const names: Readonly<Record<string, string>> = {
        "sRGB": "sRGB", "Win ": "Windows color space", "LINK": "Linked ICC profile",
        "MBED": "Embedded ICC profile",
      };
      sections.add("Color", "Color space", names[colorSpace] ?? colorSpace.trim());
    }
    if (dibSize >= 124) {
      const profileSize = u32le(r, 126);
      const profileOffset = u32le(r, 122);
      if (profileSize > 0 && 14 + profileOffset + profileSize <= r.length) {
        describeIcc(sections, r.bytes(14 + profileOffset, profileSize), null);
      }
    }
  }
  if (dataOffset > 0 && dataOffset < r.length) {
    structure.add("Pixel data", r.length - dataOffset);
  }
  structure.emit(sections, "Structure");
  return { format: "BMP", mime: "image/bmp", width, height };
}

function describeIco(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  const type = u16le(r, 2);
  const count = u16le(r, 4);
  sections.add("Header", "Kind", type === 2 ? "Cursor (CUR)" : "Icon (ICO)");
  sections.add("Header", "Entries", String(count));
  let width: number | null = null;
  let height: number | null = null;
  for (let i = 0; i < Math.min(count, 64); i += 1) {
    const at = 6 + i * 16;
    if (at + 16 > r.length) break;
    const entryWidth = u8(r, at) || 256;
    const entryHeight = u8(r, at + 1) || 256;
    const colors = u8(r, at + 2);
    const bpp = u16le(r, at + 6);
    const size = u32le(r, at + 8);
    const offset = u32le(r, at + 12);
    const isPng = ascii(r, offset + 1, 3) === "PNG";
    if (width === null || entryWidth > width) {
      width = entryWidth;
      height = entryHeight;
    }
    sections.add(
      "Entries",
      `${entryWidth} x ${entryHeight}`,
      `${isPng ? "PNG" : "BMP/DIB"}, ${bpp} bpp${colors ? `, ${colors} palette colors` : ""}, ${formatImageBytes(size)}`,
    );
    structure.add(`Entry ${i + 1}`, size, isPng ? "PNG" : "BMP/DIB");
  }
  structure.emit(sections, "Structure");
  return { format: type === 2 ? "CUR" : "ICO", mime: "image/x-icon", width, height };
}

/** ISO-BMFF boxes inside [start, end): name, payload offset/size. */
function* boxes(
  r: Reader,
  start: number,
  end: number,
): Generator<{ type: string; dataAt: number; size: number }> {
  let at = start;
  while (at + 8 <= end && at + 8 <= r.length) {
    let size = u32be(r, at);
    const type = ascii(r, at + 4, 4);
    let header = 8;
    if (size === 1) {
      /* 64-bit largesize; beyond Number precision only for
       * files this viewer never receives (64 MiB cap). */
      size = u32be(r, at + 8) * 2 ** 32 + u32be(r, at + 12);
      header = 16;
    } else if (size === 0) {
      size = end - at;
    }
    if (size < header || at + size > end + header) break;
    yield { type, dataAt: at + header, size: size - header };
    at += size;
  }
}

const AVIF_PRIMARIES: Readonly<Record<number, string>> = {
  1: "BT.709", 4: "BT.470M", 5: "BT.601 PAL", 6: "BT.601 NTSC",
  8: "Film", 9: "BT.2020", 10: "XYZ", 11: "DCI-P3", 12: "Display P3", 22: "EBU Tech 3213",
};
const AVIF_TRANSFER: Readonly<Record<number, string>> = {
  1: "BT.709", 4: "Gamma 2.2", 5: "Gamma 2.8", 6: "BT.601", 8: "Linear",
  13: "sRGB", 14: "BT.2020 10-bit", 15: "BT.2020 12-bit", 16: "PQ (HDR10)",
  17: "SMPTE 428", 18: "HLG",
};
const AVIF_MATRIX: Readonly<Record<number, string>> = {
  0: "Identity (RGB)", 1: "BT.709", 5: "BT.601 PAL", 6: "BT.601 NTSC",
  9: "BT.2020 non-constant", 10: "BT.2020 constant", 14: "ICtCp",
};

function describeAvif(r: Reader, sections: Sections): HeaderFacts {
  const structure = new Structure();
  let width: number | null = null;
  let height: number | null = null;
  let sequence = false;
  for (const box of boxes(r, 0, r.length)) {
    structure.add(box.type, box.size + 8);
    if (box.type === "ftyp") {
      const major = ascii(r, box.dataAt, 4);
      const brands: string[] = [];
      for (let at = box.dataAt + 8; at + 4 <= box.dataAt + box.size; at += 4) {
        brands.push(ascii(r, at, 4).trim());
      }
      sequence = major === "avis" || brands.includes("avis");
      sections.add("Header", "Brands", `${major.trim()} (compatible: ${brands.join(", ")})`);
      if (sequence) sections.add("Header", "Animation", "AVIF image sequence (avis)");
    }
    if (box.type === "meta") {
      /* meta is a full box: 4 bytes version/flags first. */
      for (const child of boxes(r, box.dataAt + 4, box.dataAt + box.size)) {
        structure.add(`meta/${child.type}`, child.size + 8);
        if (child.type === "iprp") {
          for (const ipco of boxes(r, child.dataAt, child.dataAt + child.size)) {
            if (ipco.type !== "ipco") continue;
            for (const prop of boxes(r, ipco.dataAt, ipco.dataAt + ipco.size)) {
              structure.add(`ipco/${prop.type}`, prop.size + 8);
              if (prop.type === "ispe" && prop.size >= 12) {
                width = u32be(r, prop.dataAt + 4);
                height = u32be(r, prop.dataAt + 8);
              } else if (prop.type === "pixi" && prop.size >= 5) {
                const channels = u8(r, prop.dataAt + 4);
                const depths: number[] = [];
                for (let i = 0; i < channels; i += 1) {
                  depths.push(u8(r, prop.dataAt + 5 + i));
                }
                sections.add("Header", "Bit depth", `${depths.join("/")} bits per channel`);
              } else if (prop.type === "colr" && prop.size >= 4) {
                const kind = ascii(r, prop.dataAt, 4);
                if (kind === "nclx" && prop.size >= 11) {
                  const primaries = u16be(r, prop.dataAt + 4);
                  const transfer = u16be(r, prop.dataAt + 6);
                  const matrix = u16be(r, prop.dataAt + 8);
                  const range = u8(r, prop.dataAt + 10) >> 7;
                  sections.add(
                    "Color",
                    "Color description",
                    `${AVIF_PRIMARIES[primaries] ?? `Primaries ${primaries}`}, ${AVIF_TRANSFER[transfer] ?? `transfer ${transfer}`}, ${AVIF_MATRIX[matrix] ?? `matrix ${matrix}`}, ${range ? "full" : "limited"} range`,
                  );
                } else if (kind === "rICC" || kind === "prof") {
                  describeIcc(sections, r.bytes(prop.dataAt + 4, prop.size - 4), null);
                }
              } else if (prop.type === "av1C" && prop.size >= 4) {
                const profile = u8(r, prop.dataAt) & 0x07;
                const flags = u8(r, prop.dataAt + 1);
                const depth = flags & 0x40 ? ((flags >> 4) & 0x03) === 3 ? 12 : 10 : 8;
                const mono = flags & 0x08;
                const subsampling = mono
                  ? "monochrome"
                  : flags & 0x04
                    ? flags & 0x02 ? "4:2:0" : "4:2:2"
                    : "4:4:4";
                sections.add(
                  "Header",
                  "AV1 configuration",
                  `Profile ${profile}, ${depth}-bit, ${subsampling}`,
                );
              } else if (prop.type === "auxC") {
                const urn = ascii(r, prop.dataAt + 4, Math.min(prop.size - 4, 64)).replace(/\0.*$/, "");
                if (urn) sections.add("Header", "Auxiliary image", urn);
              }
            }
          }
        }
        if (child.type === "iinf") {
          /* Item info entries name their type; an Exif or XMP
           * item is worth stating even though its payload sits
           * behind iloc extents this walk does not follow. */
          const text = ascii(r, child.dataAt, Math.min(child.size, 8192));
          if (text.includes("Exif")) sections.add("Metadata", "EXIF item", "Present (in meta/iinf)");
          if (text.includes("mime") && text.includes("xmp")) {
            sections.add("Metadata", "XMP item", "Present (in meta/iinf)");
          }
        }
      }
    }
  }
  structure.emit(sections, "Structure");
  return { format: "AVIF", mime: "image/avif", width, height };
}

/* ---- entry points ---- */

async function inspect(r: Reader, expectedMime: string | null): Promise<ImageInfo> {
  const sections = new Sections();
  const magic = r.bytes(0, 16);
  let facts: HeaderFacts;
  if (
    magic.length >= 8 &&
    magic[0] === 0x89 && ascii(r, 1, 3) === "PNG" &&
    magic[4] === 0x0d && magic[5] === 0x0a && magic[6] === 0x1a && magic[7] === 0x0a
  ) {
    facts = await describePng(r, sections);
  } else if (magic[0] === 0xff && magic[1] === 0xd8) {
    facts = describeJpeg(r, sections);
  } else if (ascii(r, 0, 3) === "GIF") {
    facts = describeGif(r, sections);
  } else if (ascii(r, 0, 4) === "RIFF" && ascii(r, 8, 4) === "WEBP") {
    facts = describeWebp(r, sections);
  } else if (ascii(r, 0, 2) === "BM") {
    facts = describeBmp(r, sections);
  } else if (
    magic[0] === 0 && magic[1] === 0 &&
    (u16le(r, 2) === 1 || u16le(r, 2) === 2) && u16le(r, 4) > 0
  ) {
    facts = describeIco(r, sections);
  } else if (ascii(r, 4, 4) === "ftyp") {
    facts = describeAvif(r, sections);
  } else {
    facts = { format: "Unknown", mime: "", width: null, height: null };
    sections.add("Header", "Magic bytes", [...magic.slice(0, 8)].map((b) => b.toString(16).padStart(2, "0")).join(" "));
  }

  /* Header section first, whatever order the walk added rows:
   * rebuild with identity rows leading. */
  const identity = new Sections();
  identity.add("Header", "Format", facts.format);
  if (expectedMime && facts.mime && expectedMime !== facts.mime) {
    identity.add(
      "Header",
      "Extension mismatch",
      `File name suggests ${expectedMime}, magic bytes say ${facts.mime}`,
    );
  }
  if (facts.width !== null && facts.height !== null && facts.width > 0 && facts.height > 0) {
    identity.add("Header", "Dimensions", `${facts.width} x ${facts.height} px`);
    identity.add("Header", "Aspect ratio", aspectRatio(facts.width, facts.height));
    const megapixels = (facts.width * facts.height) / 1_000_000;
    if (megapixels >= 0.1) {
      identity.add("Header", "Megapixels", megapixels.toFixed(2));
    }
  }
  identity.add("Header", "File size", formatImageBytes(r.length));

  const rest = sections.build();
  const headerRows = rest.find((section) => section.title === "Header")?.rows ?? [];
  const merged: ImageInfoSection[] = [
    { title: "Header", rows: [...identity.build()[0]?.rows ?? [], ...headerRows] },
    ...rest.filter((section) => section.title !== "Header"),
  ];
  return { format: facts.format, width: facts.width, height: facts.height, sections: merged };
}

/** Inspect image bytes. `expectedMime` is the MIME the file
 * name claimed; a mismatch with the magic bytes is reported. */
export function inspectImage(
  bytes: Uint8Array,
  expectedMime: string | null = null,
): Promise<ImageInfo> {
  return inspect(byteReader(bytes), expectedMime);
}

/** Inspect the base64 payload of a data URL without decoding
 * the whole image a second time. */
export function inspectImageBase64(
  payload: string,
  expectedMime: string | null = null,
): Promise<ImageInfo> {
  return inspect(base64Reader(payload), expectedMime);
}
