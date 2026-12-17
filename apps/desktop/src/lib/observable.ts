/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Small reusable primitives for the editor store: a typed
 * listener set and a serial operation queue. */

/** A set of listeners sharing one call signature. Adding
 * returns the unsubscribe function. */
export class ListenerSet<Args extends unknown[]> {
  #listeners = new Set<(...args: Args) => void>();

  get size(): number {
    return this.#listeners.size;
  }

  add(listener: (...args: Args) => void): () => void {
    this.#listeners.add(listener);
    return () => {
      this.#listeners.delete(listener);
    };
  }

  emit(...args: Args): void {
    for (const listener of this.#listeners) listener(...args);
  }
}

/** Runs asynchronous operations one at a time, in submission
 * order. A failed operation reports through `onError` and
 * never blocks the operations behind it. */
export class SerialQueue {
  #tail: Promise<void> = Promise.resolve();
  #onError: (error: unknown) => void;

  constructor(onError: (error: unknown) => void) {
    this.#onError = onError;
  }

  enqueue(operation: () => Promise<void>): Promise<void> {
    const run = async (): Promise<void> => {
      try {
        await operation();
      } catch (error) {
        this.#onError(error);
      }
    };
    this.#tail = this.#tail.then(run, run);
    return this.#tail;
  }
}
