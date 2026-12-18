/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Merge and agent-transaction review over Tauri IPC. Rust
 * DTOs are snake_case, normalized here once. Sessions live
 * backend-side; the panel sends resolutions and approvals,
 * and applied results update the document registry through
 * the same stats path as every other edit. */

import type {
  AgentApplied,
  AgentProposal,
  AgentProposalInput,
  Backend,
  MergeResolution,
  MergeSegment,
  MergeSession,
  ReviewList,
  Stats,
} from "./types";
import type { Invoke } from "./tauri-lsp";

type MergeSegmentDto =
  | { kind: "stable"; text: string; truncated: boolean; bytes: number }
  | {
      kind: "conflict";
      index: number;
      base: string;
      base_truncated: boolean;
      base_bytes: number;
      ours: string;
      ours_truncated: boolean;
      ours_bytes: number;
      theirs: string;
      theirs_truncated: boolean;
      theirs_bytes: number;
    };

interface MergeSessionDto {
  id: number;
  document_id: number;
  document_name: string;
  base_name: string;
  theirs_name: string;
  conflicts: number;
  segments: MergeSegmentDto[];
  segments_total: number;
  segments_truncated: boolean;
}

interface AgentProposalDto {
  id: number;
  document_id: number;
  document_name: string;
  title: string;
  valid: boolean;
  failures: string[];
  edits: {
    start: number;
    end: number;
    expected: string;
    expected_truncated: boolean;
    replacement: string;
    replacement_truncated: boolean;
  }[];
}

interface AgentAppliedDto {
  id: number;
  document_id: number;
  document_name: string;
  title: string;
  edit_count: number;
}

function normalizeSegment(dto: MergeSegmentDto): MergeSegment {
  if (dto.kind === "stable") return dto;
  return {
    kind: "conflict",
    index: dto.index,
    base: dto.base,
    baseTruncated: dto.base_truncated,
    baseBytes: dto.base_bytes,
    ours: dto.ours,
    oursTruncated: dto.ours_truncated,
    oursBytes: dto.ours_bytes,
    theirs: dto.theirs,
    theirsTruncated: dto.theirs_truncated,
    theirsBytes: dto.theirs_bytes,
  };
}

function normalizeMerge(dto: MergeSessionDto): MergeSession {
  return {
    id: dto.id,
    documentId: dto.document_id,
    documentName: dto.document_name,
    baseName: dto.base_name,
    theirsName: dto.theirs_name,
    conflicts: dto.conflicts,
    segments: dto.segments.map(normalizeSegment),
    segmentsTotal: dto.segments_total,
    segmentsTruncated: dto.segments_truncated,
  };
}

function normalizeProposal(dto: AgentProposalDto): AgentProposal {
  return {
    id: dto.id,
    documentId: dto.document_id,
    documentName: dto.document_name,
    title: dto.title,
    valid: dto.valid,
    failures: dto.failures,
    edits: dto.edits.map((edit) => ({
      start: edit.start,
      end: edit.end,
      expected: edit.expected,
      expectedTruncated: edit.expected_truncated,
      replacement: edit.replacement,
      replacementTruncated: edit.replacement_truncated,
    })),
  };
}

function normalizeApplied(dto: AgentAppliedDto): AgentApplied {
  return {
    id: dto.id,
    documentId: dto.document_id,
    documentName: dto.document_name,
    title: dto.title,
    editCount: dto.edit_count,
  };
}

type ReviewBackend = Pick<
  Backend,
  | "mergeStart"
  | "mergeApply"
  | "mergeDiscard"
  | "agentPropose"
  | "agentApply"
  | "agentDiscard"
  | "agentRollback"
  | "agentDiscardApplied"
  | "reviewList"
>;

export function createReviewBackend(
  invoke: Invoke,
  upsert: (stats: Stats) => Stats,
): ReviewBackend {
  return {
    async mergeStart(
      documentId: number,
      basePath: string,
      theirsPath: string,
      unit: "line" | "block",
    ): Promise<MergeSession> {
      return normalizeMerge(
        await invoke<MergeSessionDto>("merge_start", {
          documentId,
          basePath,
          theirsPath,
          unit,
        }),
      );
    },
    async mergeApply(
      sessionId: number,
      resolutions: MergeResolution[],
    ): Promise<{ stats: Stats; changed: boolean }> {
      const result = await invoke<{ stats: Stats; changed: boolean }>(
        "merge_apply",
        { sessionId, resolutions },
      );
      upsert(result.stats);
      return result;
    },
    async mergeDiscard(sessionId: number): Promise<void> {
      await invoke("merge_discard", { sessionId });
    },
    async agentPropose(input: AgentProposalInput): Promise<AgentProposal> {
      return normalizeProposal(
        await invoke<AgentProposalDto>("agent_propose", {
          proposal: {
            document_id: input.documentId,
            title: input.title,
            precondition: input.precondition,
            edits: input.edits,
          },
        }),
      );
    },
    async agentApply(
      proposalId: number,
    ): Promise<{ stats: Stats; applied: AgentApplied }> {
      const result = await invoke<{
        stats: Stats;
        applied: AgentAppliedDto;
      }>("agent_apply", { proposalId });
      upsert(result.stats);
      return { stats: result.stats, applied: normalizeApplied(result.applied) };
    },
    async agentDiscard(proposalId: number): Promise<void> {
      await invoke("agent_discard", { proposalId });
    },
    async agentRollback(
      appliedId: number,
    ): Promise<{ stats: Stats; applied: AgentApplied }> {
      const result = await invoke<{
        stats: Stats;
        applied: AgentAppliedDto;
      }>("agent_rollback", { appliedId });
      upsert(result.stats);
      return { stats: result.stats, applied: normalizeApplied(result.applied) };
    },
    async agentDiscardApplied(appliedId: number): Promise<void> {
      await invoke("agent_discard_applied", { appliedId });
    },
    async reviewList(): Promise<ReviewList> {
      const dto = await invoke<{
        merges: MergeSessionDto[];
        proposals: AgentProposalDto[];
        applied: AgentAppliedDto[];
      }>("review_list");
      return {
        merges: dto.merges.map(normalizeMerge),
        proposals: dto.proposals.map(normalizeProposal),
        applied: dto.applied.map(normalizeApplied),
      };
    },
  };
}
