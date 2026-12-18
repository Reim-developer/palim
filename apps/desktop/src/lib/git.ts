/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type { GitChangeKind, GitEntry, GitStatus } from "@palim/editor-core";

/* Pure presentation rules for the Git panel: branch label,
 * section split, badges, and when Commit may run. Kept out of
 * the component so they are unit-tested directly. */

/** Branch line parts, each shown once: the branch (or detached
 * id), its upstream, and the ahead/behind distance. */
export function branchParts(status: GitStatus): {
  name: string;
  upstream: string | null;
  distance: string | null;
} {
  const name = status.branch
    ? status.unborn
      ? `${status.branch} (no commits yet)`
      : status.branch
    : status.detached
      ? `detached at ${status.detached}`
      : "HEAD";
  const distance =
    status.ahead > 0 || status.behind > 0
      ? [
          status.ahead > 0 ? `ahead ${status.ahead}` : null,
          status.behind > 0 ? `behind ${status.behind}` : null,
        ]
          .filter(Boolean)
          .join(" · ")
      : null;
  return { name, upstream: status.upstream, distance };
}

export function stagedEntries(entries: readonly GitEntry[]): GitEntry[] {
  return entries.filter((entry) => entry.staged !== null);
}

export function unstagedEntries(entries: readonly GitEntry[]): GitEntry[] {
  return entries.filter((entry) => entry.unstaged !== null);
}

/** Paths one stage/unstage action names: a rename moves both
 * sides together, everything else is the file alone. */
export function entryPaths(entry: GitEntry): string[] {
  return entry.oldPath ? [entry.path, entry.oldPath] : [entry.path];
}

const BADGES: Record<GitChangeKind, string> = {
  added: "A",
  modified: "M",
  deleted: "D",
  renamed: "R",
  typechange: "T",
  untracked: "?",
  conflicted: "!",
};

export function kindBadge(kind: GitChangeKind): string {
  return BADGES[kind];
}

export function kindLabel(kind: GitChangeKind): string {
  return kind === "typechange" ? "type changed" : kind;
}

/** File name and containing folder, for the two-tone row. */
export function splitPath(path: string): { name: string; directory: string } {
  const slash = path.lastIndexOf("/");
  return slash === -1
    ? { name: path, directory: "" }
    : { name: path.slice(slash + 1), directory: path.slice(0, slash) };
}

/** Commit may run only with a message, something staged (or a
 * merge to conclude), and no unresolved conflicts. The backend
 * enforces the same rules; this only drives the button. */
export function canCommit(status: GitStatus | null, message: string): boolean {
  if (!status || status.state !== "ok") return false;
  if (message.trim() === "") return false;
  if (status.conflictedTotal > 0) return false;
  if (status.operation !== null && status.operation !== "merge") return false;
  return status.stagedTotal > 0 || status.operation === "merge";
}

/** The +/- marker a diff line kind renders with. */
export function diffPrefix(kind: "meta" | "hunk" | "context" | "add" | "del"): string {
  switch (kind) {
    case "add":
      return "+";
    case "del":
      return "-";
    case "context":
      return " ";
    default:
      return "";
  }
}

/** Whether a branch row offers switch/delete: local,
 * non-current branches only. Remote-tracking branches are
 * shown for context; switching to one would detach HEAD,
 * which this panel does not do implicitly. */
export function branchActions(branch: {
  remote: boolean;
  current: boolean;
}): { switchable: boolean; deletable: boolean } {
  const local = !branch.remote && !branch.current;
  return { switchable: local, deletable: local };
}

/** One-line label for a stash entry: its message. The
 * index is bookkeeping that shifts; the message is what
 * the user named it. */
export function stashLabel(entry: { message: string }): string {
  return entry.message;
}
