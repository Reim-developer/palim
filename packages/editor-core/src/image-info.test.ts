/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { deflateSync } from "node:zlib";
import { describe, expect, it } from "vitest";
import { inspectImage, inspectImageBase64 } from "./image-info";
import type { ImageInfo } from "./image-info";

function row(info: ImageInfo, label: string): string | undefined {
  for (const section of info.sections) {
    for (const entry of section.rows) {
      if (entry.label === label) return entry.value;
    }
  }
  return undefined;
}

function concat(parts: Uint8Array[]): Uint8Array {
  const total = parts.reduce((sum, part) => sum + part.length, 0);
  const out = new Uint8Array(total);
  let at = 0;
  for (const part of parts) {
    out.set(part, at);
    at += part.length;
  }
  return out;
}

function ascii(text: string): Uint8Array {
  return Uint8Array.from([...text].map((char) => char.charCodeAt(0)));
}

function u32be(value: number): Uint8Array {
  return Uint8Array.of(value >>> 24, value >>> 16, value >>> 8, value);
}
function u16be(value: number): Uint8Array {
  return Uint8Array.of(value >>> 8, value);
}
function u16le(value: number): Uint8Array {
  return Uint8Array.of(value, value >>> 8);
}
function u32le(value: number): Uint8Array {
  return Uint8Array.of(value, value >>> 8, value >>> 16, value >>> 24);
}

/** Minimal ICC profile: header plus one 'desc' tag. */
function iccProfile(description: string): Uint8Array {
  const descText = ascii(`${description}\0`);
  const desc = concat([
    ascii("desc"), u32be(0), u32be(descText.length), descText,
  ]);
  const header = new Uint8Array(128);
  const view = new DataView(header.buffer);
  const total = 128 + 4 + 12 + desc.length;
  view.setUint32(0, total);
  header.set(ascii("lcms"), 4);
  header[8] = 4;
  header[9] = 0x30;
  header.set(ascii("mntr"), 12);
  header.set(ascii("RGB "), 16);
  header.set(ascii("XYZ "), 20);
  header.set(ascii("acsp"), 36);
  view.setUint32(64, 1);
  return concat([
    header,
    u32be(1),
    ascii("desc"), u32be(144), u32be(desc.length),
    desc,
  ]);
}

/** Little-endian TIFF: Make/Model in IFD0, exposure data in
 * the Exif sub-IFD, GPS coordinates in the GPS sub-IFD. */
function exifTiff(): Uint8Array {
  const header = concat([ascii("II"), u16le(42), u32le(8)]);
  /* Layout: header(8) IFD0, ExifIFD, GPSIFD, then overflow data.
   * IFD0: Make, Model, Orientation, Exif ptr, GPS ptr = 5. */
  const ifd0At = 8;
  const exifAt = ifd0At + 2 + 5 * 12 + 4;
  /* ExifIFD: ExposureTime, FNumber, ISO, FocalLength = 4. */
  const gpsAt = exifAt + 2 + 4 * 12 + 4;
  /* GPSIFD: LatRef, Lat, LonRef, Lon = 4. */
  const dataAt = gpsAt + 2 + 4 * 12 + 4;
  const make = ascii("Canon\0");
  const model = ascii("Canon EOS R5\0");
  const rationals: [number, number][] = [
    [1, 250], [28, 10], [50, 1],
    [21, 1], [1, 1], [384, 10],
    [105, 1], [50, 1], [0, 1],
  ];
  const makeAt = dataAt;
  const modelAt = makeAt + make.length;
  const rationalAt = modelAt + model.length;
  const entry = (
    tag: number, type: number, count: number, value: Uint8Array,
  ): Uint8Array => {
    const field = new Uint8Array(4);
    field.set(value.subarray(0, 4));
    return concat([u16le(tag), u16le(type), u32le(count), field]);
  };
  const rationalBytes = concat(
    rationals.map(([num, den]) => concat([u32le(num), u32le(den)])),
  );
  const rationalField = (index: number) => u32le(rationalAt + index * 8);
  return concat([
    header,
    u16le(5),
    entry(0x010f, 2, make.length, u32le(makeAt)),
    entry(0x0110, 2, model.length, u32le(modelAt)),
    entry(0x0112, 3, 1, u16le(6)),
    entry(0x8769, 4, 1, u32le(exifAt)),
    entry(0x8825, 4, 1, u32le(gpsAt)),
    u32le(0),
    u16le(4),
    entry(0x829a, 5, 1, rationalField(0)),
    entry(0x829d, 5, 1, rationalField(1)),
    entry(0x8827, 3, 1, u16le(400)),
    entry(0x920a, 5, 1, rationalField(2)),
    u32le(0),
    u16le(4),
    entry(1, 2, 2, ascii("N\0")),
    entry(2, 5, 3, rationalField(3)),
    entry(3, 2, 2, ascii("E\0")),
    entry(4, 5, 3, rationalField(6)),
    u32le(0),
    make, model, rationalBytes,
  ]);
}

function pngChunk(type: string, data: Uint8Array): Uint8Array {
  /* CRC is filled with a real value by the crc32 below. */
  const body = concat([ascii(type), data]);
  return concat([u32be(data.length), body, u32be(crc32(body))]);
}

function crc32(bytes: Uint8Array): number {
  let crc = 0xffffffff;
  for (const byte of bytes) {
    crc ^= byte;
    for (let k = 0; k < 8; k += 1) {
      crc = crc & 1 ? 0xedb88320 ^ (crc >>> 1) : crc >>> 1;
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function samplePng(): Uint8Array {
  const ihdr = concat([
    u32be(960), u32be(600), Uint8Array.of(8, 6, 0, 0, 1),
  ]);
  const iccp = concat([
    ascii("Display P3\0"), Uint8Array.of(0),
    deflateSync(iccProfile("Display P3")),
  ]);
  const text = concat([ascii("Author\0"), ascii("Scheherazade")]);
  return concat([
    Uint8Array.of(0x89), ascii("PNG"), Uint8Array.of(0x0d, 0x0a, 0x1a, 0x0a),
    pngChunk("IHDR", ihdr),
    pngChunk("gAMA", u32be(45455)),
    pngChunk("iCCP", iccp),
    pngChunk("tEXt", text),
    pngChunk("eXIf", exifTiff()),
    pngChunk("IDAT", deflateSync(new Uint8Array(64))),
    pngChunk("IEND", new Uint8Array(0)),
  ]);
}

function jpegSegment(marker: number, data: Uint8Array): Uint8Array {
  return concat([Uint8Array.of(0xff, marker), u16be(data.length + 2), data]);
}

function sampleJpeg(): Uint8Array {
  const jfif = concat([
    ascii("JFIF\0"), Uint8Array.of(1, 2, 1), u16be(300), u16be(300),
    Uint8Array.of(0, 0),
  ]);
  const exif = concat([ascii("Exif\0\0"), exifTiff()]);
  const profile = iccProfile("sRGB IEC61966-2.1");
  const icc = concat([
    ascii("ICC_PROFILE\0"), Uint8Array.of(1, 1), profile,
  ]);
  const sof = concat([
    Uint8Array.of(8), u16be(4000), u16be(6000), Uint8Array.of(3),
    Uint8Array.of(1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1),
  ]);
  const sos = Uint8Array.of(3, 1, 0, 2, 0x11, 3, 0x11, 0, 63, 0);
  return concat([
    Uint8Array.of(0xff, 0xd8),
    jpegSegment(0xe0, jfif),
    jpegSegment(0xe1, exif),
    jpegSegment(0xe2, icc),
    jpegSegment(0xc2, sof),
    jpegSegment(0xda, sos),
    Uint8Array.of(0x11, 0x22, 0xff, 0x00, 0x33),
    Uint8Array.of(0xff, 0xd9),
  ]);
}

describe("inspectImage PNG", () => {
  it("reports header, ICC, EXIF, text, CRC and structure", async () => {
    const info = await inspectImage(samplePng(), "image/png");
    expect(info.format).toBe("PNG");
    expect(row(info, "Dimensions")).toBe("960 x 600 px");
    expect(row(info, "Aspect ratio")).toBe("8:5");
    expect(row(info, "Color model")).toBe("RGBA");
    expect(row(info, "Interlace")).toBe("Adam7");
    expect(row(info, "Gamma")).toBe("0.455");
    expect(row(info, "ICC profile")).toBe("Display P3");
    expect(row(info, "ICC details")).toContain("Display class");
    expect(row(info, "Author")).toBe("Scheherazade");
    expect(row(info, "Camera")).toBe("Canon EOS R5");
    expect(row(info, "Chunk CRCs")).toContain("Valid");
    expect(row(info, "IDAT")).toBeDefined();
  });

  it("flags an extension mismatch from magic bytes", async () => {
    const info = await inspectImage(samplePng(), "image/jpeg");
    expect(row(info, "Extension mismatch")).toContain("image/png");
  });
});

describe("inspectImage JPEG", () => {
  it("reports progressive SOF, JFIF, EXIF exposure and ICC", async () => {
    const info = await inspectImage(sampleJpeg(), "image/jpeg");
    expect(info.format).toBe("JPEG");
    expect(row(info, "Dimensions")).toBe("6000 x 4000 px");
    expect(row(info, "Encoding")).toBe("Progressive DCT");
    expect(row(info, "Resolution")).toBe("300 x 300 DPI");
    expect(row(info, "Camera")).toBe("Canon EOS R5");
    expect(row(info, "Exposure")).toBe("1/250 s");
    expect(row(info, "Aperture")).toBe("f/2.8");
    expect(row(info, "ISO")).toBe("400");
    expect(row(info, "Focal length")).toBe("50 mm");
    expect(row(info, "Orientation")).toContain("Rotated 90 CW");
    expect(row(info, "GPS")).toBe("21.027333, 105.833333");
    expect(row(info, "ICC profile")).toBe("sRGB IEC61966-2.1");
    expect(row(info, "Scan data")).toContain("entropy-coded");
  });

  it("base64 inspection matches byte inspection", async () => {
    const bytes = sampleJpeg();
    const payload = Buffer.from(bytes).toString("base64");
    const fromBytes = await inspectImage(bytes, "image/jpeg");
    const fromBase64 = await inspectImageBase64(payload, "image/jpeg");
    expect(fromBase64).toEqual(fromBytes);
  });
});

describe("inspectImage other formats", () => {
  it("reads GIF frames and loop count", async () => {
    const frame = concat([
      Uint8Array.of(0x21, 0xf9, 4, 0), u16le(50), Uint8Array.of(0, 0),
      Uint8Array.of(0x2c), u16le(0), u16le(0), u16le(2), u16le(2),
      Uint8Array.of(0, 2, 2, 0x44, 0x01, 0),
    ]);
    const gif = concat([
      ascii("GIF89a"), u16le(2), u16le(2), Uint8Array.of(0, 0, 0),
      Uint8Array.of(0x21, 0xff, 11), ascii("NETSCAPE2.0"),
      Uint8Array.of(3, 1), u16le(0), Uint8Array.of(0),
      frame, frame,
      Uint8Array.of(0x3b),
    ]);
    const info = await inspectImage(gif, "image/gif");
    expect(row(info, "Frames")).toBe("2");
    expect(row(info, "Animation")).toContain("loops forever");
  });

  it("reads WebP lossless dimensions and EXIF chunk", async () => {
    const chunk = (type: string, data: Uint8Array) =>
      concat([ascii(type), u32le(data.length), data,
        ...(data.length % 2 ? [Uint8Array.of(0)] : [])]);
    const bits = (319) | (239 << 14) | (1 << 28);
    const vp8l = concat([Uint8Array.of(0x2f), u32le(bits >>> 0)]);
    const body = concat([ascii("WEBP"), chunk("VP8L", vp8l), chunk("EXIF", exifTiff())]);
    const webp = concat([ascii("RIFF"), u32le(body.length), body]);
    const info = await inspectImage(webp, "image/webp");
    expect(row(info, "Dimensions")).toBe("320 x 240 px");
    expect(row(info, "Encoding")).toBe("Lossless (VP8L)");
    expect(row(info, "Camera")).toBe("Canon EOS R5");
  });

  it("reads BMP and ICO headers", async () => {
    const bmp = new Uint8Array(54);
    bmp.set(ascii("BM"));
    const view = new DataView(bmp.buffer);
    view.setUint32(2, 54, true);
    view.setUint32(10, 54, true);
    view.setUint32(14, 40, true);
    view.setInt32(18, 640, true);
    view.setInt32(22, -480, true);
    view.setUint16(26, 1, true);
    view.setUint16(28, 24, true);
    const bmpInfo = await inspectImage(bmp, "image/bmp");
    expect(row(bmpInfo, "Dimensions")).toBe("640 x 480 px");
    expect(row(bmpInfo, "Row order")).toBe("Top-down");

    const png = samplePng();
    const ico = concat([
      u16le(0), u16le(1), u16le(1),
      Uint8Array.of(0, 0, 0, 0), u16le(1), u16le(32),
      u32le(png.length), u32le(22),
      png,
    ]);
    const icoInfo = await inspectImage(ico, "image/x-icon");
    expect(row(icoInfo, "256 x 256")).toContain("PNG");
  });

  it("reads AVIF ispe, pixi, colr and av1C boxes", async () => {
    const box = (type: string, data: Uint8Array) =>
      concat([u32be(data.length + 8), ascii(type), data]);
    const ftyp = box("ftyp", concat([ascii("avif"), u32be(0), ascii("avif"), ascii("mif1")]));
    const ispe = box("ispe", concat([u32be(0), u32be(1920), u32be(1080)]));
    const pixi = box("pixi", concat([u32be(0), Uint8Array.of(3, 10, 10, 10)]));
    const colr = box("colr", concat([
      ascii("nclx"), u16be(9), u16be(16), u16be(9), Uint8Array.of(0x80),
    ]));
    const av1c = box("av1C", Uint8Array.of(0x81, 0x40, 0, 0));
    const ipco = box("ipco", concat([ispe, pixi, colr, av1c]));
    const iprp = box("iprp", ipco);
    const meta = box("meta", concat([u32be(0), iprp]));
    const avif = concat([ftyp, meta, box("mdat", Uint8Array.of(1, 2, 3))]);
    const info = await inspectImage(avif, "image/avif");
    expect(info.format).toBe("AVIF");
    expect(row(info, "Dimensions")).toBe("1920 x 1080 px");
    expect(row(info, "Bit depth")).toBe("10/10/10 bits per channel");
    expect(row(info, "Color description")).toContain("BT.2020");
    expect(row(info, "Color description")).toContain("PQ (HDR10)");
    expect(row(info, "AV1 configuration")).toContain("10-bit");
  });

  it("never throws on truncated or unknown input", async () => {
    const truncated = await inspectImage(samplePng().subarray(0, 40), "image/png");
    expect(truncated.format).toBe("PNG");
    const unknown = await inspectImage(Uint8Array.of(1, 2, 3, 4), null);
    expect(unknown.format).toBe("Unknown");
    expect(row(unknown, "Magic bytes")).toBeDefined();
  });
});
