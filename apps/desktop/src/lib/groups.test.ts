/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";

import {
  groupLeaf,
  layoutGroupIds,
  neighborGroupId,
  removeFromLayout,
  setLayoutRatio,
  splitLayout,
} from "@/lib/groups";
import type { LayoutNode } from "@/lib/groups";

describe("editor group layout", () => {
  it("splits right and down into nested groups in visual order", () => {
    let layout: LayoutNode = groupLeaf(1);
    layout = splitLayout(layout, 1, "row", 2, 10);
    layout = splitLayout(layout, 2, "column", 3, 11);
    expect(layoutGroupIds(layout)).toEqual([1, 2, 3]);
    if (layout.kind !== "split") throw new Error("expected split");
    expect(layout.orientation).toBe("row");
    if (layout.second.kind !== "split") throw new Error("expected split");
    expect(layout.second.orientation).toBe("column");
  });

  it("removing a group gives its area to the sibling", () => {
    let layout: LayoutNode = groupLeaf(1);
    layout = splitLayout(layout, 1, "row", 2, 10);
    layout = splitLayout(layout, 2, "column", 3, 11);
    const without = removeFromLayout(layout, 2);
    expect(without && layoutGroupIds(without)).toEqual([1, 3]);
    const single = removeFromLayout(without as LayoutNode, 3);
    expect(single).toEqual(groupLeaf(1));
    expect(removeFromLayout(single as LayoutNode, 1)).toBeNull();
  });

  it("clamps split ratios and wraps neighbor focus", () => {
    let layout: LayoutNode = groupLeaf(1);
    layout = splitLayout(layout, 1, "row", 2, 10);
    layout = splitLayout(layout, 2, "row", 3, 11);
    const resized = setLayoutRatio(layout, 10, 0.99);
    if (resized.kind !== "split") throw new Error("expected split");
    expect(resized.ratio).toBe(0.9);
    expect(neighborGroupId(layout, 3, 1)).toBe(1);
    expect(neighborGroupId(layout, 1, -1)).toBe(3);
    expect(neighborGroupId(layout, 99, 1)).toBe(99);
  });
});
