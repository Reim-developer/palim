/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Editor group layout: a binary tree of groups, as in VS Code's
 * grid. A leaf is one editor group (its own tab row and view);
 * a split node divides its area between two children along a
 * row (side by side) or a column (stacked), with `ratio` the
 * fraction of the area the first child keeps. Every operation
 * returns a new tree; the store owns the current one. */

export type SplitOrientation = "row" | "column";

export type LayoutNode =
  | { kind: "group"; groupId: number }
  | {
      kind: "split";
      id: number;
      orientation: SplitOrientation;
      ratio: number;
      first: LayoutNode;
      second: LayoutNode;
    };

export function groupLeaf(groupId: number): LayoutNode {
  return { kind: "group", groupId };
}

/** Group ids in visual order: first child before second. */
export function layoutGroupIds(node: LayoutNode): number[] {
  if (node.kind === "group") return [node.groupId];
  return [...layoutGroupIds(node.first), ...layoutGroupIds(node.second)];
}

/** Replaces one group leaf with a split of itself and a new
 * group. Splitting right puts the new group second in a row;
 * splitting down puts it second in a column. */
export function splitLayout(
  node: LayoutNode,
  groupId: number,
  orientation: SplitOrientation,
  newGroupId: number,
  splitId: number,
): LayoutNode {
  if (node.kind === "group") {
    if (node.groupId !== groupId) return node;
    return {
      kind: "split",
      id: splitId,
      orientation,
      ratio: 0.5,
      first: node,
      second: groupLeaf(newGroupId),
    };
  }
  return {
    ...node,
    first: splitLayout(node.first, groupId, orientation, newGroupId, splitId),
    second: splitLayout(node.second, groupId, orientation, newGroupId, splitId),
  };
}

/** Removes a group; its sibling takes the split's whole area.
 * Removing the last group yields null. */
export function removeFromLayout(
  node: LayoutNode,
  groupId: number,
): LayoutNode | null {
  if (node.kind === "group") {
    return node.groupId === groupId ? null : node;
  }
  const first = removeFromLayout(node.first, groupId);
  const second = removeFromLayout(node.second, groupId);
  if (first === null) return second;
  if (second === null) return first;
  return { ...node, first, second };
}

/** Sets one split's ratio, clamped so neither side vanishes. */
export function setLayoutRatio(
  node: LayoutNode,
  splitId: number,
  ratio: number,
): LayoutNode {
  if (node.kind === "group") return node;
  if (node.id === splitId) {
    return { ...node, ratio: Math.min(0.9, Math.max(0.1, ratio)) };
  }
  return {
    ...node,
    first: setLayoutRatio(node.first, splitId, ratio),
    second: setLayoutRatio(node.second, splitId, ratio),
  };
}

/** The group after (or before) one in visual order, wrapping. */
export function neighborGroupId(
  node: LayoutNode,
  groupId: number,
  direction: 1 | -1,
): number {
  const ids = layoutGroupIds(node);
  const at = ids.indexOf(groupId);
  if (at === -1 || ids.length === 0) return groupId;
  return ids[(at + direction + ids.length) % ids.length] ?? groupId;
}
