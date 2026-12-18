/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Desktop capabilities with an honest empty answer in the
 * preview: language servers, Git status, native path pickers,
 * review, and plugins report themselves unavailable instead
 * of being faked. The desktop-only methods that refuse with
 * an error live in memory-desktop. */

import type {
  GitBackend,
  LspBackend,
  PluginBackend,
  ReviewBackend,
  WorkspaceBackend,
} from "./types";

type MemoryUnavailableFacet = LspBackend &
  Pick<GitBackend, "gitStatus"> &
  Pick<WorkspaceBackend, "pickFilePath" | "pickDirectoryPath"> &
  Pick<ReviewBackend, "reviewList"> &
  Pick<PluginBackend, "pluginList">;

export function createMemoryUnavailableFacet(): MemoryUnavailableFacet {
  return {
    /* No subprocesses in a browser tab: language servers are a
     * desktop capability, reported as such. */
    async lspStatus() {
      return {
        state: "unsupported" as const,
        server: null,
        language: null,
        message: "",
      };
    },
    async lspDiagnostics() {
      return [];
    },
    async lspCompletion() {
      return [];
    },
    async lspHover() {
      return null;
    },
    async lspDefinition() {
      return [];
    },
    async lspPrepareRename() {
      return null;
    },
    async lspRename() {
      return { files: [] };
    },
    async lspReferences() {
      return [];
    },
    async lspCodeActions() {
      return [];
    },
    async lspResolveCodeAction(_id, action) {
      return action;
    },
    async lspExecuteCommand() {
      return { files: 0, edits: 0, savedFiles: 0 };
    },
    async lspApplyEdit() {
      return { files: 0, edits: 0, savedFiles: 0 };
    },
    async lspSignatureHelp() {
      return null;
    },
    /* No filesystem in a browser tab: Git, databases,
     * review, and plugins are desktop capabilities,
     * reported as such instead of faked. */
    async gitStatus() {
      return {
        state: "unavailable" as const,
        message: "Git is available in the desktop app",
        root: null,
        branch: null,
        detached: null,
        unborn: false,
        upstream: null,
        ahead: 0,
        behind: 0,
        operation: null,
        entries: [],
        stagedTotal: 0,
        unstagedTotal: 0,
        untrackedTotal: 0,
        conflictedTotal: 0,
        truncated: false,
      };
    },
    async pickFilePath(): Promise<null> {
      return null;
    },
    async pickDirectoryPath(): Promise<null> {
      return null;
    },
    async reviewList() {
      return { merges: [], proposals: [], applied: [] };
    },
    async pluginList() {
      return [];
    },
  };
}
