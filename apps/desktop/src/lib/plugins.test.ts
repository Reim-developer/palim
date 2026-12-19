/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import {
  editedCopyName,
  imageEditorPlugins,
  parsePluginArgs,
  pluginValueText,
} from "./plugins";
import type { PluginSummary } from "@palim/editor-core";

describe("parsePluginArgs", () => {
  it("maps integers to i64 and fractions to f64", () => {
    expect(parsePluginArgs("[1, 2.5, -3]")).toEqual([
      { kind: "i64", value: 1 },
      { kind: "f64", value: 2.5 },
      { kind: "i64", value: -3 },
    ]);
    expect(parsePluginArgs("")).toEqual([]);
  });

  it("rejects non-numeric arguments", () => {
    expect(() => parsePluginArgs('["x"]')).toThrow("not a number");
    expect(() => parsePluginArgs("{}")).toThrow("JSON array");
  });
});

describe("pluginValueText", () => {
  it("renders the scalar", () => {
    expect(pluginValueText({ kind: "i32", value: 7 })).toBe("7");
  });
});

describe("imageEditorPlugins", () => {
  const summary = (over: Partial<PluginSummary>): PluginSummary => ({
    id: 1,
    name: "image-editor",
    version: "0.1.0",
    directory: "/plugins/image-editor",
    enabled: true,
    capabilities: [],
    granted: [],
    exports: ["transform_image"],
    textExports: ["transform_image"],
    ...over,
  });

  it("keeps only enabled plugins exporting transform_image", () => {
    const kept = summary({});
    expect(
      imageEditorPlugins([
        kept,
        summary({ id: 2, enabled: false }),
        summary({ id: 3, textExports: ["upper"] }),
      ]),
    ).toEqual([kept]);
  });
});

describe("editedCopyName", () => {
  it("replaces the extension with -edited.png", () => {
    expect(editedCopyName("photo.jpg")).toBe("photo-edited.png");
    expect(editedCopyName("archive.tar.png")).toBe("archive.tar-edited.png");
    expect(editedCopyName("photo")).toBe("photo-edited.png");
  });
});
