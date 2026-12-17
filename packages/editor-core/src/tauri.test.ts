/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { afterEach, describe, expect, it } from "vitest";
import { createBackend } from "./index";
import { hasTauri } from "./tauri";

/* Regression: a preview host may set the `isTauri` flag that
 * @tauri-apps/api checks without providing the IPC bridge, so
 * the File menu died with "window.__TAURI_INTERNALS__ is
 * undefined" on the first invoke. Backend selection must
 * require the real bridge, not the flag. */
describe("hasTauri", () => {
  const globals = globalThis as Record<string, unknown>;

  afterEach(() => {
    delete globals.window;
    delete globals.isTauri;
  });

  it("rejects the isTauri flag without the IPC bridge", () => {
    globals.isTauri = true;
    globals.window = {};
    expect(hasTauri()).toBe(false);
    expect(createBackend().kind).toBe("memory");
  });

  it("accepts a real IPC bridge", () => {
    globals.window = { __TAURI_INTERNALS__: { invoke: () => undefined } };
    expect(hasTauri()).toBe(true);
  });

  it("rejects a bridge without invoke", () => {
    globals.window = { __TAURI_INTERNALS__: {} };
    expect(hasTauri()).toBe(false);
  });
});
