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

/** Largest proposal text accepted, matching the backend
 * bound on edit text plus JSON overhead. */
export const MAX_PROPOSAL_TEXT_BYTES = 4 * 1024 * 1024;
/** Most edits in one proposal, as the backend enforces. */
export const MAX_PROPOSAL_EDITS = 1000;
/** Most edit text in one proposal, as the backend enforces. */
export const MAX_PROPOSAL_EDIT_BYTES = 2 * 1024 * 1024;

/** Parses proposal JSON: `{ title, precondition, edits:
 * [{ start, end, expected, replacement }] }` with byte
 * offsets into the document. Every field is explicit:
 * a missing title or precondition is malformed, never
 * defaulted, and unknown fields are refused so a typo
 * cannot silently drop part of a proposal. Throws with a
 * readable reason. */
export function parseProposal(text: string): ParsedProposal {
  if (new TextEncoder().encode(text).length > MAX_PROPOSAL_TEXT_BYTES) {
    throw new Error("Proposal is too large");
  }
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw new Error("Proposal is not valid JSON");
  }
  if (typeof value !== "object" || value === null || Array.isArray(value)) {
    throw new Error("Proposal must be a JSON object");
  }
  const record = value as Record<string, unknown>;
  for (const key of Object.keys(record)) {
    if (key !== "title" && key !== "precondition" && key !== "edits") {
      throw new Error(`Proposal has an unknown field: ${key}`);
    }
  }
  const title = record.title;
  if (
    typeof title !== "string" ||
    title.trim() === "" ||
    [...title].length > 200
  ) {
    throw new Error("Proposal needs a title of 1-200 characters");
  }
  const precondition = record.precondition;
  if (
    precondition !== null &&
    (typeof precondition !== "string" ||
      !/^[0-9a-fA-F]{64}$/.test(precondition))
  ) {
    throw new Error(
      "Proposal precondition must be null or a 64-character hex hash",
    );
  }
  if (
    !Array.isArray(record.edits) ||
    record.edits.length === 0 ||
    record.edits.length > MAX_PROPOSAL_EDITS
  ) {
    throw new Error(
      `Proposal needs a non-empty edits array of at most ${MAX_PROPOSAL_EDITS}`,
    );
  }
  let editBytes = 0;
  const edits = record.edits.map((edit, index) => {
    if (typeof edit !== "object" || edit === null || Array.isArray(edit)) {
      throw new Error(`Edit ${index + 1} must be an object`);
    }
    const fields = edit as Record<string, unknown>;
    for (const key of Object.keys(fields)) {
      if (
        key !== "start" &&
        key !== "end" &&
        key !== "expected" &&
        key !== "replacement"
      ) {
        throw new Error(`Edit ${index + 1} has an unknown field: ${key}`);
      }
    }
    const { start, end, expected, replacement } = fields;
    if (
      typeof start !== "number" ||
      typeof end !== "number" ||
      !Number.isSafeInteger(start) ||
      !Number.isSafeInteger(end) ||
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
    editBytes +=
      new TextEncoder().encode(expected).length +
      new TextEncoder().encode(replacement).length;
    if (editBytes > MAX_PROPOSAL_EDIT_BYTES) {
      throw new Error("Proposal edit text is too large");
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
