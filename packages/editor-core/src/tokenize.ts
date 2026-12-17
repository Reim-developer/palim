/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */

/* Syntax tinting for display only; the document is plain text.
 * One pass over a line: comments, strings, numbers, keywords,
 * punctuation. Anything unrecognized renders unstyled. */

export type TokenClass =
  | ""
  | "syn-comment"
  | "syn-string"
  | "syn-number"
  | "syn-keyword"
  | "syn-property"
  | "syn-punct";

export type TokenizeLanguage = "generic" | "jsonc";

export interface Token {
  text: string;
  cls: TokenClass;
}

export const KEYWORDS: ReadonlySet<string> = new Set(
  (
    "fn let mut pub struct enum impl trait match if else for while loop return " +
    "const static ref move type where async await crate mod use self Self super " +
    "SELECT FROM WHERE GROUP BY ORDER LIMIT HAVING JOIN LEFT RIGHT INNER OUTER ON " +
    "AS AND OR NOT NULL INSERT INTO VALUES UPDATE DELETE CREATE TABLE INDEX " +
    "DISTINCT COUNT interval now true false"
  ).split(/\s+/),
);

export function tokenize(
  text: string,
  language: TokenizeLanguage = "generic",
): Token[] {
  const tokens: Token[] = [];
  const pattern =
    /(\/\/.*$|\/\*.*?(?:\*\/|$)|--.*$|#.*$)|("(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*')|\b(\d[\d_]*(?:\.\d+)?)\b|([A-Za-z_][A-Za-z0-9_]*)|(\s+)|(.)/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(text)) !== null) {
    const [whole, comment, string, number, word] = match;
    if (whole === undefined) break;
    let cls: TokenClass = "";
    if (comment) cls = "syn-comment";
    else if (string) {
      /* In JSONC a string followed by ":" is a property name. */
      cls =
        language === "jsonc" &&
        string.startsWith('"') &&
        /^\s*:/.test(text.slice(pattern.lastIndex))
          ? "syn-property"
          : "syn-string";
    }
    else if (number) cls = "syn-number";
    else if (word && KEYWORDS.has(word)) cls = "syn-keyword";
    else if (/^[^\w\s]$/.test(whole)) cls = "syn-punct";
    tokens.push({ text: whole, cls });
    if (whole.length === 0) pattern.lastIndex += 1;
  }
  return tokens;
}
