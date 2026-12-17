/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Raster images open as read-only image documents, never as
 * decoded text. The webview's own decoder renders them, so the
 * supported set is what an <img> element decodes in WebKitGTK,
 * WebView2, and browsers: PNG, JPEG, GIF, WebP, AVIF, BMP, and
 * ICO. SVG stays a text document on purpose: it is XML the user
 * may want to edit. TIFF and HEIC are absent because the
 * webview cannot decode them; claiming support would show a
 * broken image. */

const IMAGE_MIME_BY_EXTENSION: Readonly<Record<string, string>> = {
  png: "image/png",
  apng: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  jfif: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  ico: "image/x-icon",
};

/** Largest image handed to the webview as a data URL. Beyond
 * this the viewer reports the size instead of holding the file
 * plus its base64 form (a third larger) in memory. */
export const MAX_IMAGE_BYTES = 64 * 1024 * 1024;

/** MIME type when `name` is a viewable raster image, else null. */
export function imageMimeForName(name: string): string | null {
  const dot = name.lastIndexOf(".");
  if (dot <= 0 || dot === name.length - 1) return null;
  const extension = name.slice(dot + 1).toLowerCase();
  return IMAGE_MIME_BY_EXTENSION[extension] ?? null;
}

/** Data URL for image bytes, encoded in chunks so a large
 * image never becomes one giant argument list. */
export function imageDataUrl(mime: string, bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let at = 0; at < bytes.length; at += chunk) {
    binary += String.fromCharCode(...bytes.subarray(at, at + chunk));
  }
  return `data:${mime};base64,${btoa(binary)}`;
}
