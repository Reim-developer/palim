/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* The windows-1258 package ships types but its package.json
 * exports map does not expose them, so TypeScript cannot
 * resolve them. This declares the two functions Palim uses. */
declare module "windows-1258" {
  export function encode(
    text: string,
    options?: { mode: "fatal" | "replacement" },
  ): Uint16Array;
  export function decode(
    buffer: Uint16Array | Uint8Array | string,
    options?: { mode: "fatal" | "replacement" },
  ): string;
}
