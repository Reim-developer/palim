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

/* Display tinting only: past this length a line renders plain
 * instead of allocating a token per character. */
export const MAX_TOKENIZE_LENGTH = 10_000;

export function tokenize(
  text: string,
  language: TokenizeLanguage = "generic",
): Token[] {
  if (text.length > MAX_TOKENIZE_LENGTH) return [{ text, cls: "" }];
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
      let property = false;
      if (language === "jsonc" && string.startsWith('"')) {
        let i = pattern.lastIndex;
        while (i < text.length && /\s/.test(text[i] ?? "")) i += 1;
        property = text[i] === ":";
      }
      cls = property ? "syn-property" : "syn-string";
    }
    else if (number) cls = "syn-number";
    else if (word && KEYWORDS.has(word)) cls = "syn-keyword";
    else if (/^[^\w\s]$/.test(whole)) cls = "syn-punct";
    tokens.push({ text: whole, cls });
    if (whole.length === 0) pattern.lastIndex += 1;
  }
  return tokens;
}
