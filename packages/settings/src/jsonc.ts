/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* JSONC through Microsoft's jsonc-parser, the parser VS Code
 * itself uses. This module is only an adapter: it maps the
 * library's fault-tolerant tree and parse errors onto Palim's
 * diagnostic shape (offset range plus line/column), and adds
 * the duplicate-property warning the library does not emit.
 * Parsing, comment handling, trailing commas, and string
 * escapes are the library's, never reimplemented here. */

import { parseTree, printParseErrorCode } from "jsonc-parser";
import type { Node, ParseError } from "jsonc-parser";

export type DiagnosticSeverity = "error" | "warning" | "info";

export interface Diagnostic {
  severity: DiagnosticSeverity;
  message: string;
  start: number;
  end: number;
  line: number;
  column: number;
  endLine: number;
  endColumn: number;
  suggestion?: string;
  /** Set only on the cap summary: how many diagnostics it
   * stands for, so capping an already capped list again (after
   * validation added its own) keeps the omitted count exact
   * instead of counting the summary as one diagnostic. */
  omittedCount?: number;
}

export type JsonKind = "object" | "array" | "string" | "number" | "boolean" | "null";

export interface JsonProperty {
  key: string;
  keyStart: number;
  keyEnd: number;
  value: JsonNode;
}

export interface JsonNode {
  kind: JsonKind;
  start: number;
  end: number;
  value: unknown;
  properties?: JsonProperty[];
  items?: JsonNode[];
}

export interface JsoncParse {
  root: JsonNode | null;
  diagnostics: Diagnostic[];
}

/** Line starts of a document, built once so that producing many
 * diagnostics stays linear in the document size instead of
 * rescanning from the start for every diagnostic. */
function lineStarts(text: string): number[] {
  const starts = [0];
  let index = text.indexOf("\n");
  while (index !== -1) {
    starts.push(index + 1);
    index = text.indexOf("\n", index + 1);
  }
  return starts;
}

/** Code points in `text[0..offset]` for every offset, built in
 * one pass. A column is then a subtraction, never a rescan of
 * the line: with many diagnostics on one long line, rescanning
 * the line prefix for each one is quadratic in the line length.
 * A low surrogate following a high surrogate adds no code
 * point, matching iteration over the text; an offset between
 * the pair counts the high surrogate alone. */
function codePointPrefix(text: string): Uint32Array {
  const prefix = new Uint32Array(text.length + 1);
  let count = 0;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    const isLowSurrogate = code >= 0xdc00 && code <= 0xdfff;
    const previous = index > 0 ? text.charCodeAt(index - 1) : 0;
    const followsHighSurrogate = previous >= 0xd800 && previous <= 0xdbff;
    if (!(isLowSurrogate && followsHighSurrogate)) count += 1;
    prefix[index + 1] = count;
  }
  return prefix;
}

function positionIn(
  text: string,
  starts: readonly number[],
  prefix: Uint32Array,
  offset: number,
): { line: number; column: number } {
  const clamped = Math.max(0, Math.min(offset, text.length));
  let low = 0;
  let high = starts.length - 1;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if ((starts[middle] as number) <= clamped) low = middle;
    else high = middle - 1;
  }
  const lineStart = starts[low] as number;
  return {
    line: low,
    column: (prefix[clamped] as number) - (prefix[lineStart] as number),
  };
}

/** Line and code-point column of an offset, both zero-based. */
export function positionAt(
  text: string,
  offset: number,
): { line: number; column: number } {
  return positionIn(text, lineStarts(text), codePointPrefix(text), offset);
}

export type DiagnosticFactory = (
  severity: DiagnosticSeverity,
  message: string,
  start: number,
  end: number,
  suggestion?: string,
) => Diagnostic;

/** Most diagnostics one document reports. Beyond this the
 * remainder is summarized in one diagnostic, so a hostile or
 * accidental document cannot make the interface render an
 * unbounded list. Validation itself stays linear either way. */
export const MAX_DIAGNOSTICS = 500;

/** Caps a diagnostic list at {@link MAX_DIAGNOSTICS}, replacing
 * the omitted tail with one summary at the first omitted
 * position. The summary is an error when any omitted
 * diagnostic is. Capping is idempotent and exact on an
 * already capped list: a prior summary is never shown as a
 * diagnostic of its own, and the diagnostics it stands for
 * stay counted, so validation diagnostics added after parsing
 * cannot push the list past the cap or shrink the count. */
export function capDiagnostics(diagnostics: Diagnostic[]): Diagnostic[] {
  const total = diagnostics.reduce(
    (sum, diagnostic) => sum + (diagnostic.omittedCount ?? 1),
    0,
  );
  if (total <= MAX_DIAGNOSTICS) return diagnostics;
  const real = diagnostics.filter(
    (diagnostic) => diagnostic.omittedCount === undefined,
  );
  const priorSummaries = diagnostics.filter(
    (diagnostic) => diagnostic.omittedCount !== undefined,
  );
  const shown = real.slice(0, MAX_DIAGNOSTICS - 1);
  const omitted = real.slice(MAX_DIAGNOSTICS - 1);
  const omittedCount = total - shown.length;
  const first = omitted[0] ?? (priorSummaries[0] as Diagnostic);
  const summary: Diagnostic = {
    severity:
      omitted.some((diagnostic) => diagnostic.severity === "error") ||
      priorSummaries.some((diagnostic) => diagnostic.severity === "error")
        ? "error"
        : "warning",
    message: `Too many diagnostics; ${omittedCount} more are not shown`,
    start: first.start,
    end: first.end,
    line: first.line,
    column: first.column,
    endLine: first.endLine,
    endColumn: first.endColumn,
    omittedCount,
  };
  return [...shown, summary];
}

/** A diagnostic factory for one document. The line and
 * code-point indexes are built once, in one pass each; each
 * diagnostic then costs a binary search and a subtraction, so
 * producing diagnostics is linear in the document size plus
 * the number of diagnostics, on one line or many. */
export function diagnosticFactory(text: string): DiagnosticFactory {
  const starts = lineStarts(text);
  const prefix = codePointPrefix(text);
  return (severity, message, start, end, suggestion) => {
    const from = positionIn(text, starts, prefix, start);
    const to = positionIn(text, starts, prefix, Math.max(start, end));
    const diagnostic: Diagnostic = {
      severity,
      message,
      start,
      end: Math.max(start, end),
      line: from.line,
      column: from.column,
      endLine: to.line,
      endColumn: to.column,
    };
    if (suggestion !== undefined) diagnostic.suggestion = suggestion;
    return diagnostic;
  };
}

export function makeDiagnostic(
  text: string,
  severity: DiagnosticSeverity,
  message: string,
  start: number,
  end: number,
  suggestion?: string,
): Diagnostic {
  return diagnosticFactory(text)(severity, message, start, end, suggestion);
}

const ERROR_MESSAGES: Record<string, string> = {
  InvalidSymbol: "Unexpected symbol",
  InvalidNumberFormat: "Invalid number",
  PropertyNameExpected: "Expected a property name in double quotes",
  ValueExpected: "Expected a value",
  ColonExpected: 'Expected ":" after the property name',
  CommaExpected: 'Expected ","',
  CloseBraceExpected: 'Expected "}"',
  CloseBracketExpected: 'Expected "]"',
  EndOfFileExpected: "Unexpected content after the settings object",
  InvalidCommentToken: "Invalid comment",
  UnexpectedEndOfComment: "Unterminated block comment",
  UnexpectedEndOfString: "Unterminated string",
  UnexpectedEndOfNumber: "Invalid number",
  InvalidUnicode: "Invalid unicode escape",
  InvalidEscapeCharacter: "Invalid escape character",
  InvalidCharacter: "Unexpected character",
};

/* Container values are not materialized: validation reads the
 * property and item structure, and computing a nested value
 * would recurse as deep as the document nests. Conversion and
 * the duplicate walk are iterative for the same reason. */
function convert(root: Node): JsonNode {
  const converted = new Map<Node, JsonNode>();
  const stack: { node: Node; expanded: boolean }[] = [
    { node: root, expanded: false },
  ];
  while (stack.length > 0) {
    const frame = stack.pop() as { node: Node; expanded: boolean };
    const { node } = frame;
    if (!frame.expanded && (node.type === "object" || node.type === "array")) {
      stack.push({ node, expanded: true });
      for (const child of node.children ?? []) {
        if (node.type === "array") {
          stack.push({ node: child, expanded: false });
        } else {
          const valueNode = child.children?.[1];
          if (valueNode) stack.push({ node: valueNode, expanded: false });
        }
      }
      continue;
    }
    const start = node.offset;
    const end = node.offset + node.length;
    if (node.type === "object") {
      const properties: JsonProperty[] = [];
      for (const property of node.children ?? []) {
        const [keyNode, valueNode] = property.children ?? [];
        if (!keyNode || !valueNode) continue;
        const value = converted.get(valueNode);
        if (!value) continue;
        properties.push({
          key: String(keyNode.value),
          keyStart: keyNode.offset,
          keyEnd: keyNode.offset + keyNode.length,
          value,
        });
      }
      converted.set(node, {
        kind: "object",
        start,
        end,
        value: undefined,
        properties,
      });
    } else if (node.type === "array") {
      const items: JsonNode[] = [];
      for (const child of node.children ?? []) {
        const item = converted.get(child);
        if (item) items.push(item);
      }
      converted.set(node, { kind: "array", start, end, value: undefined, items });
    } else {
      converted.set(node, {
        kind: node.type === "property" ? "null" : node.type,
        start,
        end,
        value: node.value,
      });
    }
  }
  return converted.get(root) as JsonNode;
}

function duplicateWarnings(
  make: DiagnosticFactory,
  root: JsonNode,
  diagnostics: Diagnostic[],
): void {
  const stack: JsonNode[] = [root];
  while (stack.length > 0) {
    const node = stack.pop() as JsonNode;
    if (node.kind === "object" && node.properties) {
      const seen = new Set<string>();
      for (const property of node.properties) {
        if (seen.has(property.key)) {
          diagnostics.push(
            make(
              "warning",
              `Duplicate property "${property.key}"; the later value wins`,
              property.keyStart,
              property.keyEnd,
            ),
          );
        }
        seen.add(property.key);
        stack.push(property.value);
      }
    }
    if (node.kind === "array" && node.items) {
      for (const item of node.items) stack.push(item);
    }
  }
}

/** Deepest nesting a settings document may use. Real settings
 * nest a few levels; the bound keeps hostile or accidental
 * deep nesting from exhausting the parser stack. */
export const MAX_SETTINGS_DEPTH = 128;

/** Offset where nesting first exceeds the bound, or -1. Strings
 * and comments do not count toward nesting. */
function excessiveDepthOffset(text: string): number {
  let depth = 0;
  let index = 0;
  while (index < text.length) {
    const char = text[index] as string;
    if (char === '"') {
      index += 1;
      while (index < text.length && text[index] !== '"') {
        if (text[index] === "\\") index += 1;
        index += 1;
      }
      index += 1;
      continue;
    }
    if (char === "/" && text[index + 1] === "/") {
      const end = text.indexOf("\n", index + 2);
      index = end === -1 ? text.length : end + 1;
      continue;
    }
    if (char === "/" && text[index + 1] === "*") {
      const end = text.indexOf("*/", index + 2);
      index = end === -1 ? text.length : end + 2;
      continue;
    }
    if (char === "{" || char === "[") {
      depth += 1;
      if (depth > MAX_SETTINGS_DEPTH) return index;
    } else if (char === "}" || char === "]") {
      depth = Math.max(0, depth - 1);
    }
    index += 1;
  }
  return -1;
}

/** Parses JSONC text. Empty or comment-only means no overrides.
 * A syntax error yields a null root so callers keep the last
 * valid settings instead of a fault-tolerant partial tree.
 * Excessively nested text is a syntax error, never a throw:
 * this runs in a document-change listener. */
export function parseJsonc(text: string): JsoncParse {
  const make = diagnosticFactory(text);
  const tooDeep = excessiveDepthOffset(text);
  if (tooDeep !== -1) {
    return {
      root: null,
      diagnostics: [
        make(
          "error",
          `Settings are nested more than ${MAX_SETTINGS_DEPTH} levels deep`,
          tooDeep,
          tooDeep + 1,
        ),
      ],
    };
  }
  const errors: ParseError[] = [];
  let tree: Node | undefined;
  try {
    tree = parseTree(text, errors, {
      allowTrailingComma: true,
      allowEmptyContent: true,
    });
  } catch {
    return {
      root: null,
      diagnostics: [make("error", "Settings could not be parsed", 0, 1)],
    };
  }
  if (errors.length > 0) {
    return {
      root: null,
      diagnostics: capDiagnostics(
        errors.map((error) =>
          make(
            "error",
            ERROR_MESSAGES[printParseErrorCode(error.error)] ??
              printParseErrorCode(error.error),
            error.offset,
            error.offset + Math.max(1, error.length),
          ),
        ),
      ),
    };
  }
  if (!tree) return { root: null, diagnostics: [] };
  const root = convert(tree);
  const diagnostics: Diagnostic[] = [];
  duplicateWarnings(make, root, diagnostics);
  return { root, diagnostics: capDiagnostics(diagnostics) };
}

/** The last property with a key, matching duplicate-key semantics. */
export function findProperty(
  node: JsonNode | null | undefined,
  key: string,
): JsonProperty | undefined {
  if (!node || node.kind !== "object" || !node.properties) return undefined;
  for (let index = node.properties.length - 1; index >= 0; index -= 1) {
    const property = node.properties[index];
    if (property && property.key === key) return property;
  }
  return undefined;
}
