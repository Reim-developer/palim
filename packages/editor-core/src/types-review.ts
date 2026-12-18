/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Merge and agent-transaction review shapes. */

export type MergeSegment =
  | {
      kind: "stable";
      text: string;
      truncated: boolean;
      bytes: number;
    }
  | {
      kind: "conflict";
      index: number;
      base: string;
      baseTruncated: boolean;
      baseBytes: number;
      ours: string;
      oursTruncated: boolean;
      oursBytes: number;
      theirs: string;
      theirsTruncated: boolean;
      theirsBytes: number;
    };

export interface MergeSession {
  id: number;
  documentId: number;
  documentName: string;
  baseName: string;
  theirsName: string;
  conflicts: number;
  segments: MergeSegment[];
  segmentsTotal: number;
  segmentsTruncated: boolean;
}

export type MergeResolution =
  | { kind: "ours" | "theirs" | "base" }
  | { kind: "custom"; custom: string };

export interface AgentEditInput {
  start: number;
  end: number;
  expected: string;
  replacement: string;
}

export interface AgentProposalInput {
  documentId: number;
  title: string;
  precondition: string | null;
  edits: AgentEditInput[];
}

export interface AgentEditPreview {
  start: number;
  end: number;
  expected: string;
  expectedTruncated: boolean;
  replacement: string;
  replacementTruncated: boolean;
}

export interface AgentProposal {
  id: number;
  documentId: number;
  documentName: string;
  title: string;
  valid: boolean;
  failures: string[];
  edits: AgentEditPreview[];
}

export interface AgentApplied {
  id: number;
  documentId: number;
  documentName: string;
  title: string;
  editCount: number;
}

export interface ReviewList {
  merges: MergeSession[];
  proposals: AgentProposal[];
  applied: AgentApplied[];
}

