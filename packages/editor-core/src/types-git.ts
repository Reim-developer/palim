/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Git panel shapes. */

export type GitChangeKind =
  | "added"
  | "modified"
  | "deleted"
  | "renamed"
  | "typechange"
  | "untracked"
  | "conflicted";

/** One changed file. Edited again after staging, it carries
 * both `staged` and `unstaged` and is listed in both sections. */
export interface GitEntry {
  /** Repository-relative path, "/" separated. */
  path: string;
  /** The real path is not valid UTF-8, so `path` is lossy and
   * the entry cannot be staged or diffed from the panel. */
  lossyPath: boolean;
  /** Previous path for a detected rename. */
  oldPath: string | null;
  staged: GitChangeKind | null;
  unstaged: GitChangeKind | null;
}

/** Repository status. `not-repository` and `unavailable` carry
 * no entries; `message` says why for `unavailable`. Totals are
 * true even when the entry list is truncated. */
export interface GitStatus {
  state: "ok" | "not-repository" | "unavailable";
  message: string;
  /** Working-tree root; entry paths are relative to it. */
  root: string | null;
  /** Branch name, null on a detached HEAD. */
  branch: string | null;
  /** Short commit id on a detached HEAD. */
  detached: string | null;
  /** Before the first commit. */
  unborn: boolean;
  upstream: string | null;
  ahead: number;
  behind: number;
  /** Operation in progress ("merge", "rebase", ...). */
  operation: string | null;
  entries: GitEntry[];
  stagedTotal: number;
  unstagedTotal: number;
  untrackedTotal: number;
  conflictedTotal: number;
  truncated: boolean;
}

export interface GitDiffLine {
  kind: "meta" | "hunk" | "context" | "add" | "del";
  text: string;
}

/** One file's bounded diff. Binary files carry no content
 * lines; `truncated` means lines past the cap were omitted. */
export interface GitDiff {
  path: string;
  staged: boolean;
  binary: boolean;
  truncated: boolean;
  lines: GitDiffLine[];
}

export interface GitCommitResult {
  id: string;
  shortId: string;
}

/** One database cell. Text and blob previews are truncated
 * backend-side; `bytes` is the true length, so a partial
 * value is never shown as whole. */

export interface GitBranch {
  name: string;
  remote: boolean;
  current: boolean;
  upstream: string | null;
  tip: string | null;
  /** Whether the tip is merged into the current branch. */
  merged: boolean;
}

export interface GitBranches {
  branches: GitBranch[];
  truncated: boolean;
}

export interface GitStashEntry {
  index: number;
  message: string;
  id: string;
}

export interface GitRemote {
  name: string;
  /** URL with any password redacted. */
  url: string | null;
}

/** Credentials for one fetch or push, never stored. */
export type GitCredentials =
  | { kind: "none" }
  | { kind: "https"; username: string; password: string }
  | {
      kind: "ssh_key";
      username: string | null;
      privateKeyPath: string;
      passphrase: string | null;
    }
  | { kind: "ssh_agent"; username: string | null };

export interface GitTransfer {
  remote: string;
  branch: string | null;
  message: string;
}

/** One segment of a merge review. Previews are bounded; the
 * exact text stays backend-side and is what apply uses. */
