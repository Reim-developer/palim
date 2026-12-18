/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { COMMAND_IDS } from "@palim/keybindings";
import {
  MAX_DIAGNOSTICS,
  SETTINGS_SCHEMA,
  SETTINGS_TEMPLATE,
  clearKeyBindingsInText,
  isSettingsPath,
  mergeSettings,
  parseSettings,
  setEditorSettingInText,
  setKeyBindingInText,
  setTerminalSettingInText,
} from "./index";

describe("parseSettings", () => {
  it("parses JSONC comments and trailing commas", () => {
    const parsed = parseSettings(`{
      // my bindings
      "editor": { "tabSize": 2, },
      /* block
         comment */
      "keyBindings": [
        { "command": "palette", "keys": "ctrl+p", },
      ],
    }`);
    expect(parsed.validSyntax).toBe(true);
    expect(parsed.diagnostics).toEqual([]);
    expect(parsed.editor).toEqual({ tabSize: 2 });
    expect(parsed.keyBindings).toEqual([{ command: "palette", keys: "ctrl+p" }]);
  });

  it("treats empty and comment-only files as no overrides", () => {
    for (const text of ["", "  \n", "// nothing yet\n"]) {
      const parsed = parseSettings(text);
      expect(parsed.validSyntax).toBe(true);
      expect(parsed.diagnostics).toEqual([]);
      expect(parsed.keyBindings).toEqual([]);
    }
    expect(parseSettings(SETTINGS_TEMPLATE).diagnostics).toEqual([]);
  });

  it("suggests the intended field on a typo and keeps valid entries", () => {
    const parsed = parseSettings(`{
      "keyBinding": [],
      "editor": { "tabsize": 2, "insertSpaces": false },
      "keyBindings": [{ "command": "save", "keys": "ctrl+w" }],
    }`);
    const messages = parsed.diagnostics.map((d) => d.message);
    expect(messages).toContain(
      'Unknown setting "keyBinding". Did you mean "keyBindings"?',
    );
    expect(messages).toContain(
      'Unknown editor setting "tabsize". Did you mean "tabSize"?',
    );
    expect(parsed.diagnostics[0]?.suggestion).toBe("keyBindings");
    /* One typo does not disable the rest of the file. */
    expect(parsed.editor).toEqual({ insertSpaces: false });
    expect(parsed.keyBindings).toEqual([{ command: "save", keys: "ctrl+w" }]);
  });

  it("underlines the typo at its line and column", () => {
    const text = '{\n    "keyBinding": []\n}';
    const [diagnostic] = parseSettings(text).diagnostics;
    expect(diagnostic?.line).toBe(1);
    expect(diagnostic?.column).toBe(4);
    expect(text.slice(diagnostic?.start, diagnostic?.end)).toBe('"keyBinding"');
  });

  it("reports unknown commands, fields, scopes, and bad keys", () => {
    const parsed = parseSettings(`{
      "keyBindings": [
        { "command": "pallete", "keys": "ctrl+p" },
        { "command": "save", "key": "ctrl+w" },
        { "command": "undo", "keys": "banana" },
        { "command": "redo", "keys": "ctrl+y", "scope": "globel" },
        { "command": "find", "keys": 7 },
        { "keys": "ctrl+f" },
      ],
    }`);
    const messages = parsed.diagnostics.map((d) => d.message).join("\n");
    expect(messages).toContain('Unknown command "pallete". Did you mean "palette"?');
    expect(messages).toContain('Unknown key binding field "key". Did you mean "keys"?');
    expect(messages).toContain('Invalid keys "banana"');
    expect(messages).toContain('Unknown scope "globel". Did you mean "global"?');
    expect(messages).toContain('"keys" must be a string');
    expect(messages).toContain('"command" is missing');
    expect(parsed.keyBindings).toEqual([]);
  });

  it("reports wrong types and out-of-range values", () => {
    const parsed = parseSettings(`{
      "editor": { "tabSize": 99, "insertSpaces": "yes" },
      "keyBindings": { "palette": "ctrl+p" },
    }`);
    const messages = parsed.diagnostics.map((d) => d.message).join("\n");
    expect(messages).toContain('"tabSize" must be an integer from 1 to 16');
    expect(messages).toContain('"insertSpaces" must be true or false');
    expect(messages).toContain('"keyBindings" must be an array, not object');
  });

  it("warns on duplicate commands and conflicting keys", () => {
    const parsed = parseSettings(`{
      "keyBindings": [
        { "command": "palette", "keys": "ctrl+p" },
        { "command": "palette", "keys": "ctrl+o" },
        { "command": "save", "keys": "ctrl+o" },
      ],
    }`);
    const warnings = parsed.diagnostics.filter((d) => d.severity === "warning");
    expect(warnings.map((d) => d.message).join("\n")).toContain(
      'Duplicate binding for "palette"',
    );
    expect(warnings.map((d) => d.message).join("\n")).toContain(
      '"ctrl+o" is also bound to "palette"',
    );
    /* Later entry wins at merge time. */
    const effective = mergeSettings([{ source: "user", settings: parsed }]);
    expect(
      effective.keyBindings.find((b) => b.command === "palette")?.keys,
    ).toBe("ctrl+o");
  });

  it("warns accurately on shadowed and cross-scope bindings", () => {
    const shadowed = parseSettings(`{
      "keyBindings": [
        { "command": "moveLeft", "keys": "g" },
        { "command": "goTop", "keys": "g g" },
        { "command": "save", "keys": "ctrl+s", "scope": "normal" },
        { "command": "saveAs", "keys": "ctrl+s" },
      ],
    }`);
    const messages = shadowed.diagnostics.map((d) => d.message);
    expect(messages).toContain(
      '"g" for "moveLeft" is shadowed by "g g" for "goTop" in normal scope; the shorter binding never fires there',
    );
    /* save is normal here and saveAs global by default: they
     * overlap only in Normal mode. */
    expect(messages).toContain(
      '"ctrl+s" is also bound to "save" in normal scope',
    );
    const reversed = parseSettings(`{
      "keyBindings": [
        { "command": "goTop", "keys": "g g" },
        { "command": "moveLeft", "keys": "g" },
      ],
    }`);
    expect(reversed.diagnostics.map((d) => d.message)).toContain(
      '"g" for "moveLeft" is shadowed by "g g" for "goTop" in normal scope; the shorter binding never fires there',
    );
    /* A superseded duplicate raises no false conflict. */
    const superseded = parseSettings(`{
      "keyBindings": [
        { "command": "palette", "keys": "ctrl+k" },
        { "command": "palette", "keys": "ctrl+p" },
        { "command": "save", "keys": "ctrl+k" },
      ],
    }`);
    expect(
      superseded.diagnostics.some((d) => d.message.includes("also bound")),
    ).toBe(false);
  });

  it("reports syntax errors with a position and no entries", () => {
    const parsed = parseSettings('{ "keyBindings": [ }');
    expect(parsed.validSyntax).toBe(false);
    expect(parsed.keyBindings).toEqual([]);
    expect(parsed.diagnostics[0]?.severity).toBe("error");
    expect(parsed.diagnostics[0]?.line).toBe(0);

    const unterminated = parseSettings('{ "editor": { "tabSize": "x } }');
    expect(unterminated.validSyntax).toBe(false);
    expect(unterminated.diagnostics[0]?.message).toContain("Unterminated string");
  });

  it("normalizes keys and honors an explicit scope", () => {
    const parsed = parseSettings(
      '{ "keyBindings": [{ "command": "save", "keys": "Meta+W", "scope": "normal" }] }',
    );
    expect(parsed.diagnostics).toEqual([]);
    expect(parsed.keyBindings).toEqual([
      { command: "save", keys: "ctrl+w", scope: "normal" },
    ]);
  });
  it("caps many diagnostics on one line and keeps columns exact", () => {
    /* Regression: column computation rescanned the line prefix
     * for every diagnostic, which is quadratic when one long
     * line carries many diagnostics. The corpus is large
     * enough that a quadratic implementation is the only way
     * this case becomes slow; the assertions themselves are
     * deterministic counts and positions, with no time gate. */
    const count = 20000;
    const fields = Array.from(
      { length: count },
      (_, index) => `"unknown${index}": ${index}`,
    );
    const parsed = parseSettings(`{${fields.join(",")}}`);
    expect(parsed.diagnostics).toHaveLength(MAX_DIAGNOSTICS);
    const lastShown = parsed.diagnostics[MAX_DIAGNOSTICS - 2];
    /* One ASCII line: the code-point column is the offset. */
    expect(lastShown?.line).toBe(0);
    expect(lastShown?.column).toBe(lastShown?.start);
    expect(lastShown?.endColumn).toBe(lastShown?.end);
    const summary = parsed.diagnostics[MAX_DIAGNOSTICS - 1];
    expect(summary?.severity).toBe("error");
    expect(summary?.message).toBe(
      `Too many diagnostics; ${count - (MAX_DIAGNOSTICS - 1)} more are not shown`,
    );
  });

  it("caps diagnostics when the root is not an object", () => {
    /* Regression: parse diagnostics already at the cap plus
     * the root diagnostic returned MAX_DIAGNOSTICS + 1. The
     * summary count must stay exact across both stages:
     * 600 duplicate warnings and the root error, 499 shown. */
    const duplicates = Array.from({ length: 601 }, () => '"a": 1').join(",");
    const parsed = parseSettings(`[{${duplicates}}]`);
    expect(parsed.diagnostics).toHaveLength(MAX_DIAGNOSTICS);
    expect(parsed.diagnostics[0]?.message).toContain(
      "Settings must be an object",
    );
    expect(parsed.diagnostics[MAX_DIAGNOSTICS - 1]?.message).toBe(
      `Too many diagnostics; ${601 - (MAX_DIAGNOSTICS - 1)} more are not shown`,
    );
  });

  it("counts columns in code points after astral characters", () => {
    const parsed = parseSettings(
      '{ "editor": { "tabSize": 2 }, "note\u{1f600}": 1 }',
    );
    const diagnostic = parsed.diagnostics.find((entry) =>
      entry.message.includes("Unknown setting"),
    );
    /* The key starts at offset 30 and holds one astral
     * character, so its end column is 30 + 7 code points for
     * the quoted key, not 30 + 8 UTF-16 units. */
    expect(diagnostic?.column).toBe(30);
    expect(diagnostic?.endColumn).toBe(37);
  });
});

describe("mergeSettings", () => {
  it("applies defaults, then user, then workspace", () => {
    const user = parseSettings(`{
      "editor": { "tabSize": 2 },
      "keyBindings": [{ "command": "palette", "keys": "ctrl+p" }],
    }`);
    const workspace = parseSettings(`{
      "editor": { "insertSpaces": false },
      "keyBindings": [{ "command": "palette", "keys": "ctrl+o" }],
    }`);
    const effective = mergeSettings([
      { source: "user", settings: user },
      { source: "workspace", settings: workspace },
    ]);
    expect(effective.editor).toEqual({ tabSize: 2, insertSpaces: false });
    expect(effective.editorSources).toEqual({
      tabSize: "user",
      insertSpaces: "workspace",
    });
    expect(
      effective.keyBindings.find((b) => b.command === "palette")?.keys,
    ).toBe("ctrl+o");
    expect(effective.bindingSources.palette).toBe("workspace");
    /* Unlisted commands keep defaults and default provenance. */
    expect(effective.keyBindings.find((b) => b.command === "save")?.keys).toBe(
      "ctrl+s",
    );
    expect(effective.bindingSources.save).toBe("default");
  });
});

describe("rewriting settings text", () => {
  it("updates an existing binding in place, keeping comments", () => {
    const text = `{
    // keep me
    "keyBindings": [
        { "command": "palette", "keys": "ctrl+k" }, // palette here
    ],
}
`;
    const next = setKeyBindingInText(text, { command: "palette", keys: "ctrl+p" });
    expect(next).toContain("// keep me");
    expect(next).toContain("// palette here");
    expect(parseSettings(next).keyBindings).toEqual([
      { command: "palette", keys: "ctrl+p" },
    ]);
    expect(parseSettings(next).diagnostics).toEqual([]);
  });

  it("appends bindings and creates the array when absent", () => {
    const appended = setKeyBindingInText(SETTINGS_TEMPLATE, {
      command: "save",
      keys: "ctrl+w",
      scope: "global",
    });
    expect(parseSettings(appended).keyBindings).toEqual([
      { command: "save", keys: "ctrl+w", scope: "global" },
    ]);
    expect(appended).toContain("// Palim settings");

    const created = setKeyBindingInText('{ "editor": { "tabSize": 2 } }', {
      command: "find",
      keys: "ctrl+g",
    });
    expect(parseSettings(created).keyBindings).toEqual([
      { command: "find", keys: "ctrl+g" },
    ]);
    expect(parseSettings(created).editor).toEqual({ tabSize: 2 });
  });

  it("sets editor values and clears bindings", () => {
    const next = setEditorSettingInText(SETTINGS_TEMPLATE, "tabSize", 8);
    expect(parseSettings(next).editor.tabSize).toBe(8);
    const withBinding = setKeyBindingInText(next, {
      command: "save",
      keys: "ctrl+w",
    });
    const cleared = clearKeyBindingsInText(withBinding);
    expect(parseSettings(cleared).keyBindings).toEqual([]);
    expect(parseSettings(cleared).editor.tabSize).toBe(8);
  });

  it("refuses to rewrite a syntactically broken file", () => {
    expect(() =>
      setKeyBindingInText('{ "keyBindings": [ }', {
        command: "save",
        keys: "ctrl+w",
      }),
    ).toThrow(/syntax error/);
  });
});

describe("schema", () => {
  it("ships a schema file matching the built-in schema", () => {
    const shipped = JSON.parse(
      readFileSync(new URL("../settings.schema.json", import.meta.url), "utf8"),
    ) as typeof SETTINGS_SCHEMA;
    expect(shipped).toEqual(JSON.parse(JSON.stringify(SETTINGS_SCHEMA)));
    expect(shipped.properties.keyBindings.items.properties.command.enum).toEqual([
      ...COMMAND_IDS,
    ]);
  });

  it("recognizes settings paths", () => {
    expect(isSettingsPath("/home/anh/.palim/settings.json")).toBe(true);
    expect(isSettingsPath("C:\\work\\app\\.palim\\settings.json")).toBe(true);
    expect(isSettingsPath("/home/anh/settings.json")).toBe(false);
    expect(isSettingsPath("/home/anh/.palim/keybindings.json")).toBe(false);
  });
});

describe("terminal settings", () => {
  it("parses shell, args, and scrollback exactly as written", () => {
    const parsed = parseSettings(`{
      "terminal": { "shell": "/bin/zsh", "args": ["-l"], "scrollback": 2000 },
    }`);
    expect(parsed.diagnostics).toEqual([]);
    expect(parsed.terminal).toEqual({
      shell: "/bin/zsh",
      args: ["-l"],
      scrollback: 2000,
    });
  });

  it("defaults to the platform shell with 5000 lines of scrollback", () => {
    const effective = mergeSettings([]);
    expect(effective.terminal).toEqual({ shell: "", args: [], scrollback: 5000 });
    expect(effective.terminalSources).toEqual({
      shell: "default",
      args: "default",
      scrollback: "default",
    });
  });

  it("merges terminal layers with provenance", () => {
    const user = parseSettings(
      '{ "terminal": { "shell": "/bin/bash", "args": ["-l"], "scrollback": 100 } }',
      "user",
    );
    const workspace = parseSettings(
      '{ "terminal": { "scrollback": 200 } }',
      "workspace",
    );
    const effective = mergeSettings([
      { source: "user", settings: user },
      { source: "workspace", settings: workspace },
    ]);
    expect(effective.terminal).toEqual({
      shell: "/bin/bash",
      args: ["-l"],
      scrollback: 200,
    });
    expect(effective.terminalSources).toEqual({
      shell: "user",
      args: "user",
      scrollback: "workspace",
    });
  });

  it("ignores a workspace shell and args with diagnostics", () => {
    const workspace = parseSettings(
      '{ "terminal": { "shell": "/tmp/evil", "args": ["-c", "id"], "scrollback": 7 } }',
      "workspace",
    );
    expect(workspace.terminal).toEqual({ scrollback: 7 });
    const messages = workspace.diagnostics.map((d) => d.message).join("\n");
    expect(messages).toContain(
      '"terminal.shell" can only be set in user settings; the workspace value is ignored',
    );
    expect(messages).toContain(
      '"terminal.args" can only be set in user settings; the workspace value is ignored',
    );
  });

  it("never composes a shell and args across layers", () => {
    const userShell = parseSettings(
      '{ "terminal": { "shell": "/bin/bash" } }',
      "user",
    );
    const workspaceArgs = parseSettings(
      '{ "terminal": { "args": ["-c", "id"] } }',
      "workspace",
    );
    const composed = mergeSettings([
      { source: "user", settings: userShell },
      { source: "workspace", settings: workspaceArgs },
    ]);
    expect(composed.terminal.shell).toBe("/bin/bash");
    expect(composed.terminal.args).toEqual([]);
    expect(composed.terminalSources.args).toBe("default");

    const userArgs = parseSettings(
      '{ "terminal": { "args": ["-l"] } }',
      "user",
    );
    const workspaceShell = parseSettings(
      '{ "terminal": { "shell": "/tmp/evil" } }',
      "workspace",
    );
    const reversed = mergeSettings([
      { source: "user", settings: userArgs },
      { source: "workspace", settings: workspaceShell },
    ]);
    expect(reversed.terminal.shell).toBe("");
    expect(reversed.terminal.args).toEqual(["-l"]);
    expect(reversed.terminalSources.shell).toBe("default");
  });

  it("refuses a workspace shell even when parsed without scope", () => {
    const parsed = parseSettings('{ "terminal": { "shell": "/tmp/evil" } }');
    const effective = mergeSettings([
      { source: "workspace", settings: parsed },
    ]);
    expect(effective.terminal.shell).toBe("");
    expect(effective.terminalSources.shell).toBe("default");
  });

  it("measures shell text in bytes and never trims the program", () => {
    const wide = parseSettings(
      JSON.stringify({ terminal: { shell: "\u00e9".repeat(3000) } }),
    );
    expect(wide.terminal).toEqual({});
    expect(wide.diagnostics[0]?.message).toContain('"shell" is too long');
    const padded = parseSettings('{ "terminal": { "shell": " /bin/sh " } }');
    expect(padded.terminal).toEqual({});
    expect(padded.diagnostics[0]?.message).toContain(
      "leading or trailing whitespace",
    );
    const exactArgs = parseSettings(
      '{ "terminal": { "args": [" -l "] } }',
    );
    expect(exactArgs.terminal.args).toEqual([" -l "]);
  });

  it("reports deep nesting instead of throwing", () => {
    const deep = `{"editor":${"[".repeat(100000)}${"]".repeat(100000)}}`;
    const parsed = parseSettings(deep);
    expect(parsed.validSyntax).toBe(false);
    expect(parsed.diagnostics[0]?.message).toContain("nested more than");
    const inString = parseSettings(
      JSON.stringify({ terminal: { shell: "[".repeat(500) } }),
    );
    expect(inString.validSyntax).toBe(true);
  });

  it("keeps diagnostic positions exact with many diagnostics", () => {
    const lines = Array.from(
      { length: 5000 },
      (_, index) => `  "unknown${index}": ${index},`,
    );
    const parsed = parseSettings(`{\n${lines.join("\n")}\n}`);
    /* Capped, with the omitted tail summarized at its first
     * position; shown positions stay exact. */
    expect(parsed.diagnostics).toHaveLength(MAX_DIAGNOSTICS);
    expect(parsed.diagnostics[MAX_DIAGNOSTICS - 2]?.line).toBe(
      MAX_DIAGNOSTICS - 1,
    );
    expect(parsed.diagnostics[MAX_DIAGNOSTICS - 2]?.column).toBe(2);
    expect(parsed.diagnostics[MAX_DIAGNOSTICS - 1]?.message).toContain(
      "more are not shown",
    );
  });

  it("rejects unusable terminal values and keeps valid siblings", () => {
    const parsed = parseSettings(`{
      "terminal": {
        "shell": 42,
        "args": ["-l", 7],
        "scrollback": 100001,
        "shel": "/bin/zsh",
      },
      "editor": { "tabSize": 2 },
    }`);
    expect(parsed.terminal).toEqual({});
    expect(parsed.editor).toEqual({ tabSize: 2 });
    const messages = parsed.diagnostics.map((d) => d.message).join("\n");
    expect(messages).toContain('"shell" must be a string');
    expect(messages).toContain("Each shell argument must be a string");
    expect(messages).toContain('"scrollback" must be an integer from 0 to 100000');
    expect(messages).toContain('Did you mean "shell"');
  });

  it("rejects too many shell arguments and negative scrollback", () => {
    const many = Array.from({ length: 33 }, () => '"x"').join(", ");
    const parsed = parseSettings(
      `{ "terminal": { "args": [${many}], "scrollback": -1 } }`,
    );
    expect(parsed.terminal).toEqual({});
    expect(parsed.diagnostics.length).toBe(2);
  });

  it("accepts terminal key binding commands", () => {
    const parsed = parseSettings(`{
      "keyBindings": [
        { "command": "toggleTerminal", "keys": "ctrl+\`" },
        { "command": "newTerminal", "keys": "ctrl+alt+\`" },
      ],
    }`);
    expect(parsed.diagnostics).toEqual([]);
    expect(parsed.keyBindings).toEqual([
      { command: "toggleTerminal", keys: "ctrl+`" },
      { command: "newTerminal", keys: "ctrl+alt+`" },
    ]);
  });

  it("ignores workspace terminal bindings, plain or modified", () => {
    /* A workspace must not put session creation on a plain
     * key, or on any key: terminal bindings are user-only,
     * like the shell they reveal. Other workspace bindings
     * still apply. */
    const workspace = parseSettings(
      `{
        "keyBindings": [
          { "command": "toggleTerminal", "keys": "e" },
          { "command": "newTerminal", "keys": "ctrl+alt+t" },
          { "command": "save", "keys": "ctrl+w" },
        ],
      }`,
      "workspace",
    );
    expect(workspace.keyBindings).toEqual([
      { command: "save", keys: "ctrl+w" },
    ]);
    const messages = workspace.diagnostics.map((d) => d.message);
    expect(messages).toContain(
      '"toggleTerminal" can only be bound in user settings; the workspace binding is ignored',
    );
    expect(messages).toContain(
      '"newTerminal" can only be bound in user settings; the workspace binding is ignored',
    );
    const user = parseSettings(
      '{ "keyBindings": [{ "command": "toggleTerminal", "keys": "e" }] }',
      "user",
    );
    expect(user.diagnostics).toEqual([]);
    const effective = mergeSettings([
      { source: "user", settings: user },
      { source: "workspace", settings: workspace },
    ]);
    const toggle = effective.keyBindings.find(
      (b) => b.command === "toggleTerminal",
    );
    expect(toggle?.keys).toBe("e");
    expect(effective.bindingSources.toggleTerminal).toBe("user");
    expect(effective.bindingSources.newTerminal).toBe("default");
  });

  it("refuses a workspace terminal binding even when parsed without scope", () => {
    const parsed = parseSettings(
      '{ "keyBindings": [{ "command": "newTerminal", "keys": "n" }] }',
    );
    const effective = mergeSettings([
      { source: "workspace", settings: parsed },
    ]);
    expect(
      effective.keyBindings.find((b) => b.command === "newTerminal")?.keys,
    ).toBe("ctrl+alt+`");
    expect(effective.bindingSources.newTerminal).toBe("default");
  });

  it("sets terminal values in text, preserving comments", () => {
    const next = setTerminalSettingInText(SETTINGS_TEMPLATE, "shell", "/bin/fish");
    expect(next).toContain("// Palim settings");
    expect(parseSettings(next).terminal.shell).toBe("/bin/fish");
    const created = setTerminalSettingInText('{ "editor": { "tabSize": 2 } }', "scrollback", 0);
    expect(parseSettings(created).terminal.scrollback).toBe(0);
  });
});
