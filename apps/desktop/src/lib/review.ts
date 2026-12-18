/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

import type {
  AgentEditInput,
  MergeResolution,
  MergeSegment,
} from "@palim/editor-core";

/* Pure rules for the Review panel: parsing a pasted agent
 * proposal and checking merge resolutions are complete.
 * The backend revalidates everything; these only shape the
 * request and drive the buttons. */

export interface ParsedProposal {
  title: string;
  precondition: string | null;
  edits: AgentEditInput[];
}

/** Parses proposal JSON: `{ title?, precondition?, edits:
 * [{ start, end, expected, replacement }] }` with byte
 * offsets into the document. Throws with a readable reason. */
export function parseProposal(text: string): ParsedProposal {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error("Proposal is not valid JSON");
  }
  if (typeof value !== "object" || value === null) {
    throw new Error("Proposal must be a JSON object");
  }
  const record = value as Record<string, unknown>;
  const title =
    typeof record.title === "string" && record.title.trim() !== ""
      ? record.title
      : "Agent proposal";
  const precondition =
    typeof record.precondition === "string" ? record.precondition : null;
  if (!Array.isArray(record.edits) || record.edits.length === 0) {
    throw new Error("Proposal needs a non-empty edits array");
  }
  const edits = record.edits.map((edit, index) => {
    if (typeof edit !== "object" || edit === null) {
      throw new Error(`Edit ${index + 1} must be an object`);
    }
    const fields = edit as Record<string, unknown>;
    const { start, end, expected, replacement } = fields;
    if (
      typeof start !== "number" ||
      typeof end !== "number" ||
      !Number.isInteger(start) ||
      !Number.isInteger(end) ||
      start < 0 ||
      end < start
    ) {
      throw new Error(`Edit ${index + 1} needs integer start <= end`);
    }
    if (typeof expected !== "string" || typeof replacement !== "string") {
      throw new Error(
        `Edit ${index + 1} needs expected and replacement text`,
      );
    }
    return { start, end, expected, replacement };
  });
  return { title, precondition, edits };
}

/** Conflict segments of a merge, in resolution order. */
export function conflictsOf(
  segments: readonly MergeSegment[],
): Extract<MergeSegment, { kind: "conflict" }>[] {
  return segments.filter(
    (segment): segment is Extract<MergeSegment, { kind: "conflict" }> =>
      segment.kind === "conflict",
  );
}

/** Whether every conflict has a chosen resolution. Custom
 * text may be empty (deleting the region is a choice). */
export function resolutionsComplete(
  conflictCount: number,
  resolutions: readonly (MergeResolution | null)[],
): boolean {
  return (
    resolutions.length === conflictCount &&
    resolutions.every((resolution) => resolution !== null)
  );
}
