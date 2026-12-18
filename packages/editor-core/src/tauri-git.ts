/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Git panel commands over Tauri IPC. Rust DTOs are snake_case,
 * normalized here once. Every mutation names its paths or its
 * message; nothing is staged or committed implicitly. */

import type {
  Backend,
  GitBranches,
  GitChangeKind,
  GitCommitResult,
  GitCredentials,
  GitDiff,
  GitRemote,
  GitStashEntry,
  GitStatus,
  GitTransfer,
} from "./types";
import type { Invoke } from "./tauri-lsp";

interface GitStatusDto {
  state: GitStatus["state"];
  message: string;
  root: string | null;
  branch: string | null;
  detached: string | null;
  unborn: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  operation: string | null;
  entries: {
    path: string;
    lossy_path: boolean;
    old_path: string | null;
    staged: GitChangeKind | null;
    unstaged: GitChangeKind | null;
  }[];
  staged_total: number;
  unstaged_total: number;
  untracked_total: number;
  conflicted_total: number;
  truncated: boolean;
}

function normalizeStatus(dto: GitStatusDto): GitStatus {
  return {
    state: dto.state,
    message: dto.message,
    root: dto.root,
    branch: dto.branch,
    detached: dto.detached,
    unborn: dto.unborn,
    upstream: dto.upstream,
    ahead: dto.ahead,
    behind: dto.behind,
    operation: dto.operation,
    entries: dto.entries.map((entry) => ({
      path: entry.path,
      lossyPath: entry.lossy_path,
      oldPath: entry.old_path,
      staged: entry.staged,
      unstaged: entry.unstaged,
    })),
    stagedTotal: dto.staged_total,
    unstagedTotal: dto.unstaged_total,
    untrackedTotal: dto.untracked_total,
    conflictedTotal: dto.conflicted_total,
    truncated: dto.truncated,
  };
}

type GitBackend = Pick<
  Backend,
  | "gitStatus"
  | "gitDiff"
  | "gitStage"
  | "gitUnstage"
  | "gitCommit"
  | "gitBranches"
  | "gitCreateBranch"
  | "gitSwitchBranch"
  | "gitDeleteBranch"
  | "gitStashList"
  | "gitStashPush"
  | "gitStashPop"
  | "gitStashDrop"
  | "gitRemotes"
  | "gitFetch"
  | "gitPush"
>;

/* Credentials cross IPC in the shape the Rust enum expects;
 * they are used for this one action and never stored. */
function credentialsDto(credentials: GitCredentials): unknown {
  switch (credentials.kind) {
    case "none":
      return { kind: "none" };
    case "https":
      return {
        kind: "https",
        username: credentials.username,
        password: credentials.password,
      };
    case "ssh_key":
      return {
        kind: "ssh_key",
        username: credentials.username,
        private_key_path: credentials.privateKeyPath,
        passphrase: credentials.passphrase,
      };
    case "ssh_agent":
      return { kind: "ssh_agent", username: credentials.username };
  }
}

export function createGitBackend(invoke: Invoke): GitBackend {
  return {
    async gitStatus(root: string): Promise<GitStatus> {
      return normalizeStatus(await invoke<GitStatusDto>("git_status", { root }));
    },
    gitDiff: (root: string, path: string, staged: boolean) =>
      invoke<GitDiff>("git_diff", { root, path, staged }),
    async gitStage(root: string, paths: string[]): Promise<void> {
      await invoke("git_stage", { root, paths });
    },
    async gitUnstage(root: string, paths: string[]): Promise<void> {
      await invoke("git_unstage", { root, paths });
    },
    async gitCommit(root: string, message: string): Promise<GitCommitResult> {
      const result = await invoke<{ id: string; short_id: string }>(
        "git_commit",
        { root, message },
      );
      return { id: result.id, shortId: result.short_id };
    },
    async gitBranches(root: string): Promise<GitBranches> {
      return invoke<GitBranches>("git_branches", { root });
    },
    async gitCreateBranch(
      root: string,
      name: string,
      checkout: boolean,
    ): Promise<void> {
      await invoke("git_create_branch", { root, name, checkout });
    },
    async gitSwitchBranch(root: string, name: string): Promise<void> {
      await invoke("git_switch_branch", { root, name });
    },
    async gitDeleteBranch(
      root: string,
      name: string,
      forceUnmerged: boolean,
    ): Promise<void> {
      await invoke("git_delete_branch", { root, name, forceUnmerged });
    },
    async gitStashList(root: string): Promise<GitStashEntry[]> {
      return invoke<GitStashEntry[]>("git_stash_list", { root });
    },
    async gitStashPush(
      root: string,
      message: string,
      includeUntracked: boolean,
      keepIndex: boolean,
    ): Promise<string> {
      const entry = await invoke<GitStashEntry>("git_stash_push", {
        root,
        message,
        includeUntracked,
        keepIndex,
      });
      return entry.id;
    },
    async gitStashPop(root: string, index: number, id: string): Promise<void> {
      await invoke("git_stash_pop", { root, index, id });
    },
    async gitStashDrop(root: string, index: number, id: string): Promise<void> {
      await invoke("git_stash_drop", { root, index, id });
    },
    async gitRemotes(root: string): Promise<GitRemote[]> {
      return invoke<GitRemote[]>("git_remotes", { root });
    },
    gitFetch: (
      root: string,
      remote: string,
      prune: boolean,
      credentials: GitCredentials,
    ) =>
      invoke<GitTransfer>("git_fetch", {
        root,
        remote,
        prune,
        credentials: credentialsDto(credentials),
      }),
    gitPush: (
      root: string,
      remote: string,
      branch: string | null,
      setUpstream: boolean,
      credentials: GitCredentials,
    ) =>
      invoke<GitTransfer>("git_push", {
        root,
        remote,
        branch,
        setUpstream,
        credentials: credentialsDto(credentials),
      }),
  };
}
