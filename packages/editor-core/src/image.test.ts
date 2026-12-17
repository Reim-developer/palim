/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";

import { imageDataUrl, imageMimeForName } from "./image";

describe("imageMimeForName", () => {
  it("recognizes the raster formats the webview decodes", () => {
    expect(imageMimeForName("photo.png")).toBe("image/png");
    expect(imageMimeForName("photo.JPG")).toBe("image/jpeg");
    expect(imageMimeForName("anim.gif")).toBe("image/gif");
    expect(imageMimeForName("photo.webp")).toBe("image/webp");
    expect(imageMimeForName("photo.avif")).toBe("image/avif");
    expect(imageMimeForName("icon.ico")).toBe("image/x-icon");
    expect(imageMimeForName("scan.bmp")).toBe("image/bmp");
  });

  it("leaves text and undecodable formats as text documents", () => {
    expect(imageMimeForName("logo.svg")).toBeNull();
    expect(imageMimeForName("scan.tiff")).toBeNull();
    expect(imageMimeForName("photo.heic")).toBeNull();
    expect(imageMimeForName("notes.md")).toBeNull();
    expect(imageMimeForName("Makefile")).toBeNull();
    expect(imageMimeForName(".png")).toBeNull();
    expect(imageMimeForName("photo.")).toBeNull();
  });
});

describe("imageDataUrl", () => {
  it("encodes bytes as a base64 data URL", () => {
    const bytes = new Uint8Array([0x89, 0x50, 0x4e, 0x47]);
    expect(imageDataUrl("image/png", bytes)).toBe(
      "data:image/png;base64,iVBORw==",
    );
  });
});
