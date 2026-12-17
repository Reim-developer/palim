/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* A JSONC parser that keeps source ranges.
 *
 * Settings are JSON with comments and trailing commas (JSONC),
 * the format editors already speak. The parser returns a node
 * tree where every value and property key knows its offset range,
 * which is what lets diagnostics underline the exact typo and
 * lets the Settings UI rewrite one value without reformatting
 * the file or dropping the user's comments.
 */

export type DiagnosticSeverity = "error" | "warning" | "info";

export interface Diagnostic {
  severity: DiagnosticSeverity;
  message: string;
  /** Offset range in the source text (UTF-16 code units). */
  start: number;
  end: number;
  /** Zero-based line and code-point column of `start`. */
  line: number;
  column: number;
  /** Zero-based line and code-point column of `end`. */
  endLine: number;
  endColumn: number;
  /** A likely intended spelling, when the error looks like a typo. */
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

class ParseFailure extends Error {
  readonly start: number;
  readonly end: number;

  constructor(message: string, start: number, end: number) {
    super(message);
    this.start = start;
    this.end = end;
  }
}

class Parser {
  readonly #text: string;
  #index = 0;
  readonly diagnostics: Diagnostic[] = [];

  constructor(text: string) {
    this.#text = text;
  }

  parse(): JsoncParse {
    try {
      this.#skipTrivia();
      if (this.#index >= this.#text.length) {
        return { root: null, diagnostics: this.diagnostics };
      }
      const root = this.#parseValue();
      this.#skipTrivia();
      if (this.#index < this.#text.length) {
        throw this.#fail(
          "Unexpected content after the settings object",
          this.#index,
          this.#index + 1,
        );
      }
      return { root, diagnostics: this.diagnostics };
    } catch (error) {
      if (error instanceof ParseFailure) {
        this.diagnostics.push(
          makeDiagnostic(this.#text, "error", error.message, error.start, error.end),
        );
        return { root: null, diagnostics: this.diagnostics };
      }
      throw error;
    }
  }

  #fail(message: string, start: number, end: number): ParseFailure {
    return new ParseFailure(message, start, Math.max(start + 1, end));
  }

  #peek(): string {
    return this.#text[this.#index] ?? "";
  }

  /* Whitespace, line comments, and block comments. */
  #skipTrivia(): void {
    for (;;) {
      const ch = this.#peek();
      if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r") {
        this.#index += 1;
        continue;
      }
      if (ch === "/" && this.#text[this.#index + 1] === "/") {
        while (this.#index < this.#text.length && this.#peek() !== "\n") {
          this.#index += 1;
        }
        continue;
      }
      if (ch === "/" && this.#text[this.#index + 1] === "*") {
        const start = this.#index;
        const close = this.#text.indexOf("*/", this.#index + 2);
        if (close === -1) {
          throw this.#fail("Unterminated block comment", start, this.#text.length);
        }
        this.#index = close + 2;
        continue;
      }
      return;
    }
  }

  #parseValue(): JsonNode {
    this.#skipTrivia();
    const start = this.#index;
    const ch = this.#peek();
    if (ch === "{") return this.#parseObject();
    if (ch === "[") return this.#parseArray();
    if (ch === '"') {
      const value = this.#parseString();
      return { kind: "string", start, end: this.#index, value };
    }
    if (ch === "-" || (ch >= "0" && ch <= "9")) return this.#parseNumber();
    for (const [literal, value] of [
      ["true", true],
      ["false", false],
      ["null", null],
    ] as const) {
      if (this.#text.startsWith(literal, this.#index)) {
        this.#index += literal.length;
        return {
          kind: value === null ? "null" : "boolean",
          start,
          end: this.#index,
          value,
        };
      }
    }
    if (ch === "") throw this.#fail("Expected a value", start, start + 1);
    throw this.#fail(`Unexpected "${ch}"`, start, start + 1);
  }

  #parseObject(): JsonNode {
    const start = this.#index;
    this.#index += 1; // {
    const properties: JsonProperty[] = [];
    const seen = new Map<string, JsonProperty>();
    this.#skipTrivia();
    if (this.#peek() === "}") {
      this.#index += 1;
      return { kind: "object", start, end: this.#index, value: {}, properties };
    }
    for (;;) {
      this.#skipTrivia();
      if (this.#peek() !== '"') {
        throw this.#fail(
          "Expected a property name in double quotes",
          this.#index,
          this.#index + 1,
        );
      }
      const keyStart = this.#index;
      const key = this.#parseString();
      const keyEnd = this.#index;
      this.#skipTrivia();
      if (this.#peek() !== ":") {
        throw this.#fail(`Expected ":" after "${key}"`, this.#index, this.#index + 1);
      }
      this.#index += 1;
      const value = this.#parseValue();
      const property: JsonProperty = { key, keyStart, keyEnd, value };
      const previous = seen.get(key);
      if (previous) {
        this.diagnostics.push(
          makeDiagnostic(
            this.#text,
            "warning",
            `Duplicate property "${key}"; the later value wins`,
            keyStart,
            keyEnd,
          ),
        );
      }
      seen.set(key, property);
      properties.push(property);
      this.#skipTrivia();
      const next = this.#peek();
      if (next === ",") {
        this.#index += 1;
        this.#skipTrivia();
        if (this.#peek() === "}") {
          this.#index += 1; // Trailing comma.
          break;
        }
        continue;
      }
      if (next === "}") {
        this.#index += 1;
        break;
      }
      throw this.#fail(
        next === "" ? 'Expected "," or "}"' : `Expected "," or "}" but found "${next}"`,
        this.#index,
        this.#index + 1,
      );
    }
    const value: Record<string, unknown> = {};
    for (const property of properties) value[property.key] = property.value.value;
    return { kind: "object", start, end: this.#index, value, properties };
  }

  #parseArray(): JsonNode {
    const start = this.#index;
    this.#index += 1; // [
    const items: JsonNode[] = [];
    this.#skipTrivia();
    if (this.#peek() === "]") {
      this.#index += 1;
      return { kind: "array", start, end: this.#index, value: [], items };
    }
    for (;;) {
      items.push(this.#parseValue());
      this.#skipTrivia();
      const next = this.#peek();
      if (next === ",") {
        this.#index += 1;
        this.#skipTrivia();
        if (this.#peek() === "]") {
          this.#index += 1; // Trailing comma.
          break;
        }
        continue;
      }
      if (next === "]") {
        this.#index += 1;
        break;
      }
      throw this.#fail(
        next === "" ? 'Expected "," or "]"' : `Expected "," or "]" but found "${next}"`,
        this.#index,
        this.#index + 1,
      );
    }
    return {
      kind: "array",
      start,
      end: this.#index,
      value: items.map((item) => item.value),
      items,
    };
  }

  #parseString(): string {
    const start = this.#index;
    this.#index += 1; // opening quote
    let result = "";
    for (;;) {
      if (this.#index >= this.#text.length) {
        throw this.#fail("Unterminated string", start, this.#text.length);
      }
      const ch = this.#text[this.#index] ?? "";
      if (ch === '"') {
        this.#index += 1;
        return result;
      }
      if (ch === "\n") {
        throw this.#fail("Unterminated string", start, this.#index);
      }
      if (ch === "\\") {
        const escape = this.#text[this.#index + 1] ?? "";
        const simple: Record<string, string> = {
          '"': '"',
          "\\": "\\",
          "/": "/",
          b: "\b",
          f: "\f",
          n: "\n",
          r: "\r",
          t: "\t",
        };
        if (escape === "u") {
          const hex = this.#text.slice(this.#index + 2, this.#index + 6);
          if (!/^[0-9a-fA-F]{4}$/.test(hex)) {
            throw this.#fail(
              "Invalid unicode escape",
              this.#index,
              this.#index + 6,
            );
          }
          result += String.fromCharCode(Number.parseInt(hex, 16));
          this.#index += 6;
          continue;
        }
        const replacement = simple[escape];
        if (replacement === undefined) {
          throw this.#fail(
            `Invalid escape "\\${escape}"`,
            this.#index,
            this.#index + 2,
          );
        }
        result += replacement;
        this.#index += 2;
        continue;
      }
      result += ch;
      this.#index += 1;
    }
  }

  #parseNumber(): JsonNode {
    const start = this.#index;
    const match = /^-?(0|[1-9]\d*)(\.\d+)?([eE][+-]?\d+)?/.exec(
      this.#text.slice(this.#index),
    );
    if (!match) throw this.#fail("Invalid number", start, start + 1);
    this.#index += match[0].length;
    return {
      kind: "number",
      start,
      end: this.#index,
      value: Number(match[0]),
    };
  }
}

/** Parses JSONC text. An empty or comment-only document parses to
 * a null root with no diagnostics: it means "no overrides". */
export function parseJsonc(text: string): JsoncParse {
  return new Parser(text).parse();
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
