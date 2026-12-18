/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import { parsePluginArgs, pluginValueText } from "./plugins";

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
