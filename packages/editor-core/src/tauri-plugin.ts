/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Plugin management over Tauri IPC. Rust DTOs are
 * snake_case, normalized here once. Grants are explicit at
 * install time and never persisted; inspecting a directory
 * loads nothing. */

import type {
  Backend,
  ImageEditOperation,
  ImageEditResult,
  ImageEditSaved,
  PluginCallResult,
  PluginManifestInfo,
  PluginSummary,
  PluginTextResult,
  PluginValue,
} from "./types";
import type { Invoke } from "./tauri-lsp";

interface PluginSummaryDto {
  id: number;
  name: string;
  version: string;
  directory: string;
  enabled: boolean;
  capabilities: string[];
  granted: string[];
  exports: string[];
  text_exports: string[];
}

function normalizeSummary(dto: PluginSummaryDto): PluginSummary {
  return {
    id: dto.id,
    name: dto.name,
    version: dto.version,
    directory: dto.directory,
    enabled: dto.enabled,
    capabilities: dto.capabilities,
    granted: dto.granted,
    exports: dto.exports,
    textExports: dto.text_exports,
  };
}

type PluginBackend = Pick<
  Backend,
  | "pluginInspect"
  | "pluginInstall"
  | "pluginList"
  | "pluginEnable"
  | "pluginDisable"
  | "pluginUninstall"
  | "pluginCall"
  | "pluginCallText"
  | "imageApplyPlugin"
  | "imageSaveEdit"
  | "imageDiscardEdit"
>;

export function createPluginBackend(invoke: Invoke): PluginBackend {
  return {
    pluginInspect: (directory: string) =>
      invoke<PluginManifestInfo>("plugin_inspect", { directory }),
    async pluginInstall(
      directory: string,
      granted: string[],
    ): Promise<PluginSummary> {
      return normalizeSummary(
        await invoke<PluginSummaryDto>("plugin_install", {
          directory,
          granted,
        }),
      );
    },
    async pluginList(): Promise<PluginSummary[]> {
      const list = await invoke<PluginSummaryDto[]>("plugin_list");
      return list.map(normalizeSummary);
    },
    async pluginEnable(id: number): Promise<PluginSummary> {
      return normalizeSummary(
        await invoke<PluginSummaryDto>("plugin_enable", { id }),
      );
    },
    async pluginDisable(id: number): Promise<PluginSummary> {
      return normalizeSummary(
        await invoke<PluginSummaryDto>("plugin_disable", { id }),
      );
    },
    async pluginUninstall(id: number): Promise<void> {
      await invoke("plugin_uninstall", { id });
    },
    async pluginCall(
      id: number,
      fn: string,
      args: PluginValue[],
    ): Promise<PluginCallResult> {
      const dto = await invoke<{
        values: PluginValue[];
        log: string[];
        dropped_log_messages: number;
      }>("plugin_call", { id, function: fn, args });
      return {
        values: dto.values,
        log: dto.log,
        droppedLogMessages: dto.dropped_log_messages,
      };
    },
    async pluginCallText(
      id: number,
      fn: string,
      text: string,
    ): Promise<PluginTextResult> {
      const dto = await invoke<{
        text: string;
        log: string[];
        dropped_log_messages: number;
      }>("plugin_call_text", { id, function: fn, text });
      return {
        text: dto.text,
        log: dto.log,
        droppedLogMessages: dto.dropped_log_messages,
      };
    },
    async imageApplyPlugin(
      documentId: number,
      pluginId: number,
      operation: ImageEditOperation,
      amount: number,
    ): Promise<ImageEditResult> {
      const dto = await invoke<{
        data_url: string;
        width: number;
        height: number;
        bytes: number;
      }>("image_apply_plugin", { documentId, pluginId, operation, amount });
      return {
        dataUrl: dto.data_url,
        width: dto.width,
        height: dto.height,
        bytes: dto.bytes,
      };
    },
    imageSaveEdit: (documentId: number, path: string) =>
      invoke<ImageEditSaved>("image_save_edit", { documentId, path }),
    async imageDiscardEdit(documentId: number): Promise<void> {
      await invoke("image_discard_edit", { documentId });
    },
  };
}
