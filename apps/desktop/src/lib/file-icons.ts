/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/**
 * File-icon color class for a file name, by extension. The
 * glyph stays one document outline; color alone separates
 * languages in the tree, as in VS Code's icon themes.
 */
const EXTENSION_CLASSES: Record<string, string> = {
  ts: "kind-typescript",
  tsx: "kind-typescript",
  mts: "kind-typescript",
  cts: "kind-typescript",
  js: "kind-javascript",
  jsx: "kind-javascript",
  mjs: "kind-javascript",
  cjs: "kind-javascript",
  rs: "kind-rust",
  py: "kind-python",
  go: "kind-go",
  c: "kind-native",
  h: "kind-native",
  cpp: "kind-native",
  cxx: "kind-native",
  hpp: "kind-native",
  hxx: "kind-native",
  java: "kind-java",
  css: "kind-style",
  scss: "kind-style",
  less: "kind-style",
  html: "kind-markup",
  htm: "kind-markup",
  json: "kind-data",
  jsonc: "kind-data",
  toml: "kind-data",
  yaml: "kind-data",
  yml: "kind-data",
  xml: "kind-data",
  sql: "kind-data",
  md: "kind-doc",
  txt: "kind-doc",
  sh: "kind-shell",
  bash: "kind-shell",
  zsh: "kind-shell",
};

export function fileIconClass(name: string): string {
  const dot = name.lastIndexOf(".");
  if (dot <= 0) return "kind-file";
  return EXTENSION_CLASSES[name.slice(dot + 1).toLowerCase()] ?? "kind-file";
}
