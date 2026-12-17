/**
 * @license
 * Copyright 2026 Scheherazade
 * SPDX-License-Identifier: Apache-2.0
 */
import { describe, expect, it } from "vitest";
import { fileIconClass } from "@/lib/file-icons";

describe("fileIconClass", () => {
  it("colors known extensions by language", () => {
    expect(fileIconClass("main.ts")).toBe("kind-typescript");
    expect(fileIconClass("app.tsx")).toBe("kind-typescript");
    expect(fileIconClass("lib.rs")).toBe("kind-rust");
    expect(fileIconClass("tool.PY")).toBe("kind-python");
  });

  it("falls back for unknown and extensionless names", () => {
    expect(fileIconClass("archive.xyz")).toBe("kind-file");
    expect(fileIconClass("Makefile")).toBe("kind-file");
    expect(fileIconClass(".gitignore")).toBe("kind-file");
  });
});
