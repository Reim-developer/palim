/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import { describe, expect, it } from "vitest";
import { ListenerSet, SerialQueue } from "./observable";

describe("ListenerSet", () => {
  it("emits to subscribers until they unsubscribe", () => {
    const listeners = new ListenerSet<[string, number]>();
    const seen: string[] = [];
    const off = listeners.add((name, count) => seen.push(`${name}:${count}`));
    listeners.emit("a", 1);
    off();
    listeners.emit("b", 2);
    expect(seen).toEqual(["a:1"]);
    expect(listeners.size).toBe(0);
  });
});

describe("SerialQueue", () => {
  it("runs operations in order and survives failures", async () => {
    const errors: unknown[] = [];
    const queue = new SerialQueue((error) => errors.push(error));
    const order: number[] = [];
    const first = queue.enqueue(async () => {
      await new Promise((resolve) => setTimeout(resolve, 5));
      order.push(1);
    });
    const second = queue.enqueue(async () => {
      order.push(2);
      throw new Error("boom");
    });
    const third = queue.enqueue(async () => {
      order.push(3);
    });
    await Promise.all([first, second, third]);
    expect(order).toEqual([1, 2, 3]);
    expect(errors).toHaveLength(1);
  });
});
