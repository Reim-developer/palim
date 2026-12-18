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
  GitChangeKind,
  GitCommitResult,
  GitDiff,
  GitStatus,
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

export function createGitBackend(
  invoke: Invoke,
): Pick<
  Backend,
  "gitStatus" | "gitDiff" | "gitStage" | "gitUnstage" | "gitCommit"
> {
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
  };
}
