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

import { getNodeValue, parseTree, printParseErrorCode } from "jsonc-parser";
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

/** Line and code-point column of an offset, both zero-based. */
export function positionAt(
  text: string,
  offset: number,
): { line: number; column: number } {
  const clamped = Math.max(0, Math.min(offset, text.length));
  let line = 0;
  let lineStart = 0;
  for (let index = 0; index < clamped; index += 1) {
    if (text[index] === "\n") {
      line += 1;
      lineStart = index + 1;
    }
  }
  return { line, column: Array.from(text.slice(lineStart, clamped)).length };
}

export function makeDiagnostic(
  text: string,
  severity: DiagnosticSeverity,
  message: string,
  start: number,
  end: number,
  suggestion?: string,
): Diagnostic {
  const from = positionAt(text, start);
  const to = positionAt(text, Math.max(start, end));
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

function convert(node: Node): JsonNode {
  const start = node.offset;
  const end = node.offset + node.length;
  if (node.type === "object") {
    const properties: JsonProperty[] = [];
    for (const property of node.children ?? []) {
      const [keyNode, valueNode] = property.children ?? [];
      if (!keyNode || !valueNode) continue;
      properties.push({
        key: String(keyNode.value),
        keyStart: keyNode.offset,
        keyEnd: keyNode.offset + keyNode.length,
        value: convert(valueNode),
      });
    }
    return { kind: "object", start, end, value: getNodeValue(node), properties };
  }
  if (node.type === "array") {
    return {
      kind: "array",
      start,
      end,
      value: getNodeValue(node),
      items: (node.children ?? []).map(convert),
    };
  }
  return {
    kind: node.type === "property" ? "null" : node.type,
    start,
    end,
    value: node.value,
  };
}

function duplicateWarnings(
  text: string,
  node: JsonNode,
  diagnostics: Diagnostic[],
): void {
  if (node.kind === "object" && node.properties) {
    const seen = new Set<string>();
    for (const property of node.properties) {
      if (seen.has(property.key)) {
        diagnostics.push(
          makeDiagnostic(
            text,
            "warning",
            `Duplicate property "${property.key}"; the later value wins`,
            property.keyStart,
            property.keyEnd,
          ),
        );
      }
      seen.add(property.key);
      duplicateWarnings(text, property.value, diagnostics);
    }
  }
  if (node.kind === "array" && node.items) {
    for (const item of node.items) duplicateWarnings(text, item, diagnostics);
  }
}

/** Parses JSONC text. Empty or comment-only means no overrides.
 * A syntax error yields a null root so callers keep the last
 * valid settings instead of a fault-tolerant partial tree. */
export function parseJsonc(text: string): JsoncParse {
  const errors: ParseError[] = [];
  const tree = parseTree(text, errors, {
    allowTrailingComma: true,
    allowEmptyContent: true,
  });
  if (errors.length > 0) {
    return {
      root: null,
      diagnostics: errors.map((error) =>
        makeDiagnostic(
          text,
          "error",
          ERROR_MESSAGES[printParseErrorCode(error.error)] ??
            printParseErrorCode(error.error),
          error.offset,
          error.offset + Math.max(1, error.length),
        ),
      ),
    };
  }
  if (!tree) return { root: null, diagnostics: [] };
  const root = convert(tree);
  const diagnostics: Diagnostic[] = [];
  duplicateWarnings(text, root, diagnostics);
  return { root, diagnostics };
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
