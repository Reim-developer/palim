/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type {
  PluginCallResult,
  PluginManifestInfo,
  PluginSummary,
  PluginTextResult,
} from "@palim/editor-core";
import { backend } from "@/lib/backend";
import { parsePluginArgs } from "@/lib/plugins";

/* Plugins panel state. Installed plugins live in the
 * desktop backend; grants are chosen here at install time
 * from what the manifest requests, defaulting to none, and
 * are never persisted. */

class PluginsStore {
  installed = $state<PluginSummary[]>([]);
  /** Manifest under review before install, with its folder. */
  inspected = $state<{ directory: string; info: PluginManifestInfo } | null>(
    null,
  );
  grants = $state<string[]>([]);
  lastCall = $state<{
    pluginId: number;
    result: PluginCallResult | PluginTextResult;
  } | null>(null);
  error = $state<string | null>(null);
  notice = $state<string | null>(null);
  busy = $state(false);

  get available(): boolean {
    return backend.kind === "tauri";
  }

  async refresh(): Promise<void> {
    if (!this.available) return;
    try {
      this.installed = await backend.pluginList();
    } catch (error) {
      this.error = String(error);
    }
  }

  async pickDirectory(): Promise<string | null> {
    return backend.pickDirectoryPath();
  }

  async inspect(directory: string): Promise<void> {
    await this.#act(async () => {
      const info = await backend.pluginInspect(directory);
      this.inspected = { directory, info };
      this.grants = [];
    });
  }

  /** Whether every requested capability is granted. The
   * host loads a plugin only with all of them, so the
   * panel offers install only in that state. */
  get grantsComplete(): boolean {
    return (
      this.inspected !== null &&
      this.inspected.info.capabilities.every((capability) =>
        this.grants.includes(capability),
      )
    );
  }

  toggleGrant(capability: string, granted: boolean): void {
    this.grants = granted
      ? [...this.grants, capability]
      : this.grants.filter((known) => known !== capability);
  }

  async install(): Promise<void> {
    if (this.inspected === null) return;
    const { directory } = this.inspected;
    const done = await this.#act(async () => {
      const summary = await backend.pluginInstall(directory, [...this.grants]);
      this.notice = `Installed ${summary.name} ${summary.version}`;
    });
    if (done) {
      this.inspected = null;
      this.grants = [];
    }
  }

  async enable(id: number): Promise<void> {
    await this.#act(async () => {
      await backend.pluginEnable(id);
    });
  }

  async disable(id: number): Promise<void> {
    await this.#act(async () => {
      await backend.pluginDisable(id);
      if (this.lastCall?.pluginId === id) this.lastCall = null;
    });
  }

  async uninstall(id: number): Promise<void> {
    await this.#act(async () => {
      await backend.pluginUninstall(id);
      if (this.lastCall?.pluginId === id) this.lastCall = null;
    });
  }

  async callText(id: number, fn: string, text: string): Promise<void> {
    await this.#act(async () => {
      this.lastCall = {
        pluginId: id,
        result: await backend.pluginCallText(id, fn, text),
      };
    });
  }

  async callScalar(id: number, fn: string, argsText: string): Promise<void> {
    let args;
    try {
      args = parsePluginArgs(argsText);
    } catch (error) {
      this.error = String(error instanceof Error ? error.message : error);
      return;
    }
    await this.#act(async () => {
      this.lastCall = {
        pluginId: id,
        result: await backend.pluginCall(id, fn, args),
      };
    });
  }

  async #act(action: () => Promise<void>): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      await action();
      return true;
    } catch (error) {
      this.error = String(error);
      return false;
    } finally {
      this.busy = false;
      await this.refresh();
    }
  }
}

export const plugins = new PluginsStore();
