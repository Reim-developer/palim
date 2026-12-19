/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type { PluginSummary, PluginValue } from "@palim/editor-core";

/* Pure rules for the Plugins panel: parsing scalar call
 * arguments. The backend validates types against the
 * export signature; this only shapes the request. */

/** Parses a JSON array of scalars into plugin values:
 * integers become i64, other numbers f64. */
export function parsePluginArgs(text: string): PluginValue[] {
  const trimmed = text.trim();
  if (trimmed === "") return [];
  let value: unknown;
  try {
    value = JSON.parse(trimmed);
  } catch {
    throw new Error("Arguments must be a JSON array of numbers");
  }
  if (!Array.isArray(value)) {
    throw new Error("Arguments must be a JSON array of numbers");
  }
  return value.map((item, index) => {
    if (typeof item !== "number" || !Number.isFinite(item)) {
      throw new Error(`Argument ${index + 1} is not a number`);
    }
    return Number.isInteger(item)
      ? { kind: "i64" as const, value: item }
      : { kind: "f64" as const, value: item };
  });
}

/** Display text for one returned plugin value. */
export function pluginValueText(value: PluginValue): string {
  return String(value.value);
}


/** Export a plugin provides to edit images. */
export const IMAGE_TRANSFORM_EXPORT = "transform_image";

/** Installed, enabled plugins that can edit images. */
export function imageEditorPlugins(
  installed: PluginSummary[],
): PluginSummary[] {
  return installed.filter(
    (plugin) =>
      plugin.enabled && plugin.textExports.includes(IMAGE_TRANSFORM_EXPORT),
  );
}

/** Default file name for an edited copy: the image name
 * with its extension replaced by "-edited.png", because
 * the edited copy is always PNG. */
export function editedCopyName(name: string): string {
  const dot = name.lastIndexOf(".");
  const stem = dot > 0 ? name.slice(0, dot) : name;
  return `${stem}-edited.png`;
}
