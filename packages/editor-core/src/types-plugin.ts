/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Plugin shapes. */

export interface PluginSummary {
  id: number;
  name: string;
  version: string;
  directory: string;
  enabled: boolean;
  /** Capabilities the manifest requests. */
  capabilities: string[];
  /** Capabilities the user granted at install time. */
  granted: string[];
  exports: string[];
  textExports: string[];
}

export interface PluginManifestInfo {
  name: string;
  version: string;
  entry: string;
  capabilities: string[];
  grantable: string[];
}

export type PluginValue =
  | { kind: "i32"; value: number }
  | { kind: "i64"; value: number }
  | { kind: "f32"; value: number }
  | { kind: "f64"; value: number };

export interface PluginCallResult {
  values: PluginValue[];
  log: string[];
  droppedLogMessages: number;
}

export interface PluginTextResult {
  text: string;
  log: string[];
  droppedLogMessages: number;
}

