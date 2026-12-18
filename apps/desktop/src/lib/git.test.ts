/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import type { GitEntry, GitStatus } from "@palim/editor-core";
import {
  branchActions,
  branchParts,
  canCommit,
  diffPrefix,
  entryPaths,
  kindBadge,
  splitPath,
  stagedEntries,
  stashLabel,
  unstagedEntries,
} from "./git";

function status(partial: Partial<GitStatus>): GitStatus {
  return {
    state: "ok",
    message: "",
    root: "/repo",
    branch: "main",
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
    ...partial,
  };
}

function entry(partial: Partial<GitEntry>): GitEntry {
  return {
    path: "a.txt",
    lossyPath: false,
    oldPath: null,
    staged: null,
    unstaged: null,
    ...partial,
  };
}

describe("branchParts", () => {
  it("names the branch, upstream, and distance once each", () => {
    expect(
      branchParts(status({ upstream: "origin/main", ahead: 2, behind: 1 })),
    ).toEqual({
      name: "main",
      upstream: "origin/main",
      distance: "ahead 2 · behind 1",
    });
    expect(branchParts(status({})).distance).toBeNull();
  });

  it("labels detached and unborn HEADs", () => {
    expect(
      branchParts(status({ branch: null, detached: "abc1234" })).name,
    ).toBe("detached at abc1234");
    expect(branchParts(status({ unborn: true })).name).toBe(
      "main (no commits yet)",
    );
  });
});

describe("entry sections", () => {
  it("lists a twice-edited file in both sections", () => {
    const both = entry({ staged: "modified", unstaged: "modified" });
    const fresh = entry({ path: "b.txt", unstaged: "untracked" });
    expect(stagedEntries([both, fresh])).toEqual([both]);
    expect(unstagedEntries([both, fresh])).toEqual([both, fresh]);
  });

  it("moves both sides of a rename together", () => {
    expect(entryPaths(entry({ path: "new.txt", oldPath: "old.txt" }))).toEqual(
      ["new.txt", "old.txt"],
    );
    expect(entryPaths(entry({}))).toEqual(["a.txt"]);
  });
});

describe("canCommit", () => {
  it("needs a message and something staged", () => {
    expect(canCommit(status({ stagedTotal: 1 }), "work")).toBe(true);
    expect(canCommit(status({ stagedTotal: 1 }), "  ")).toBe(false);
    expect(canCommit(status({}), "work")).toBe(false);
    expect(canCommit(null, "work")).toBe(false);
  });

  it("blocks on conflicts and other operations, allows concluding a merge", () => {
    expect(
      canCommit(status({ stagedTotal: 1, conflictedTotal: 1 }), "work"),
    ).toBe(false);
    expect(canCommit(status({ stagedTotal: 1, operation: "rebase" }), "work")).toBe(
      false,
    );
    expect(canCommit(status({ operation: "merge" }), "merge side")).toBe(true);
  });
});

describe("presentation bits", () => {
  it("badges, path split, and diff prefixes", () => {
    expect(kindBadge("untracked")).toBe("?");
    expect(kindBadge("conflicted")).toBe("!");
    expect(splitPath("src/deep/main.ts")).toEqual({
      name: "main.ts",
      directory: "src/deep",
    });
    expect(splitPath("main.ts")).toEqual({ name: "main.ts", directory: "" });
    expect(diffPrefix("add")).toBe("+");
    expect(diffPrefix("del")).toBe("-");
    expect(diffPrefix("context")).toBe(" ");
    expect(diffPrefix("hunk")).toBe("");
  });
});

describe("branchActions", () => {
  it("offers switch and delete only for local non-current branches", () => {
    expect(branchActions({ remote: false, current: false })).toEqual({
      switchable: true,
      deletable: true,
    });
    expect(branchActions({ remote: false, current: true })).toEqual({
      switchable: false,
      deletable: false,
    });
    expect(branchActions({ remote: true, current: false })).toEqual({
      switchable: false,
      deletable: false,
    });
  });
});

describe("stashLabel", () => {
  it("names the entry index and message", () => {
    expect(stashLabel({ index: 2, message: "WIP on main" })).toBe(
      "stash@{2} WIP on main",
    );
  });
});
