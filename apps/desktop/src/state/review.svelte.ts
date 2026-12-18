/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type {
  AgentApplied,
  AgentProposal,
  MergeResolution,
  MergeSession,
  Stats,
} from "@palim/editor-core";
import { backend } from "@/lib/backend";
import { parseProposal } from "@/lib/review";

/* Review panel state: merge sessions, agent proposals, and
 * applied transactions. Sessions live in the desktop
 * backend; this store mirrors the lists and holds the
 * per-conflict choices until Apply sends them. Applying
 * returns fresh document stats, handed to the editor so the
 * view follows the change. */

class ReviewStore {
  merges = $state<MergeSession[]>([]);
  proposals = $state<AgentProposal[]>([]);
  applied = $state<AgentApplied[]>([]);
  /** Chosen resolution per conflict, by merge session id. */
  choices = $state<Record<number, (MergeResolution | null)[]>>({});
  error = $state<string | null>(null);
  notice = $state<string | null>(null);
  busy = $state(false);

  get available(): boolean {
    return backend.kind === "tauri";
  }

  async refresh(): Promise<void> {
    if (!this.available) return;
    try {
      const list = await backend.reviewList();
      this.merges = list.merges;
      this.proposals = list.proposals;
      this.applied = list.applied;
      for (const merge of list.merges) {
        this.choices[merge.id] ??= Array.from(
          { length: merge.conflicts },
          () => null,
        );
      }
    } catch (error) {
      this.error = String(error);
    }
  }

  async pickPath(): Promise<string | null> {
    return backend.pickFilePath();
  }

  async startMerge(
    documentId: number,
    basePath: string,
    theirsPath: string,
    unit: "line" | "block",
  ): Promise<boolean> {
    return this.#act(async () => {
      const session = await backend.mergeStart(
        documentId,
        basePath,
        theirsPath,
        unit,
      );
      this.choices[session.id] = Array.from(
        { length: session.conflicts },
        () => null,
      );
      this.notice =
        session.conflicts === 0
          ? "Merge is clean; apply to take the result"
          : `${session.conflicts} conflict${session.conflicts === 1 ? "" : "s"} to resolve`;
    });
  }

  choose(
    sessionId: number,
    index: number,
    resolution: MergeResolution,
  ): void {
    const choices = this.choices[sessionId];
    if (choices) choices[index] = resolution;
  }

  async applyMerge(
    sessionId: number,
    onStats: (stats: Stats) => void,
  ): Promise<void> {
    const resolutions = (this.choices[sessionId] ?? []).filter(
      (choice): choice is MergeResolution => choice !== null,
    );
    await this.#act(async () => {
      const result = await backend.mergeApply(sessionId, resolutions);
      onStats(result.stats);
      delete this.choices[sessionId];
      this.notice = result.changed
        ? "Merge applied"
        : "Merge result matches the document; nothing changed";
    });
  }

  async discardMerge(sessionId: number): Promise<void> {
    await this.#act(async () => {
      await backend.mergeDiscard(sessionId);
      delete this.choices[sessionId];
    });
  }

  async propose(documentId: number, text: string): Promise<boolean> {
    let parsed;
    try {
      parsed = parseProposal(text);
    } catch (error) {
      this.error = String(error instanceof Error ? error.message : error);
      return false;
    }
    return this.#act(async () => {
      const proposal = await backend.agentPropose({
        documentId,
        title: parsed.title,
        precondition: parsed.precondition,
        edits: parsed.edits,
      });
      this.notice = proposal.valid
        ? "Proposal is valid; approve to apply it"
        : "Proposal does not validate against the document";
    });
  }

  async applyProposal(
    proposalId: number,
    onStats: (stats: Stats) => void,
  ): Promise<void> {
    await this.#act(async () => {
      const result = await backend.agentApply(proposalId);
      onStats(result.stats);
      this.notice = `Applied: ${result.applied.title}`;
    });
  }

  async discardProposal(proposalId: number): Promise<void> {
    await this.#act(() => backend.agentDiscard(proposalId));
  }

  async discardApplied(appliedId: number): Promise<void> {
    await this.#act(() => backend.agentDiscardApplied(appliedId));
  }

  async rollback(
    appliedId: number,
    onStats: (stats: Stats) => void,
  ): Promise<void> {
    await this.#act(async () => {
      const result = await backend.agentRollback(appliedId);
      onStats(result.stats);
      this.notice = `Rolled back: ${result.applied.title}`;
    });
  }

  async #act(action: () => Promise<void>): Promise<boolean> {
    if (this.busy) return false;
    this.busy = true;
    this.error = null;
    this.notice = null;
    try {
      await action();
      return true;
    } catch (error) {
      this.error = String(error);
      return false;
    } finally {
      this.busy = false;
      await this.refresh();
    }
  }
}

export const review = new ReviewStore();
