import { describe, expect, it } from "vitest";
import { looksLikeUnifiedDiff, parseUnifiedDiff } from "./diff-parse.ts";

describe("parseUnifiedDiff", () => {
  it("parses a two-file git diff", () => {
    const text = [
      "diff --git a/a.txt b/a.txt",
      "--- a/a.txt",
      "+++ b/a.txt",
      "@@ -1,2 +1,2 @@",
      " keep",
      "-old",
      "+new",
      "diff --git a/b.txt b/b.txt",
      "--- /dev/null",
      "+++ b/b.txt",
      "@@ -0,0 +1 @@",
      "+hello",
    ].join("\n");
    const files = parseUnifiedDiff(text);
    expect(files.map((f) => f.path)).toEqual(["a.txt", "b.txt"]);
    expect(files[0]?.stat).toEqual({ added: 1, removed: 1 });
    expect(files[1]?.stat).toEqual({ added: 1, removed: 0 });
    expect(looksLikeUnifiedDiff(text)).toBe(true);
  });

  it("reads a blank context line without its leading space and still finds the next file", () => {
    const text = [
      "--- a/x.rs",
      "+++ b/x.rs",
      "@@ -1,3 +1,3 @@",
      "fn a() {}",
      "",
      "-let x = 1;",
      "+let x = 2;",
      "--- a/y.rs",
      "+++ b/y.rs",
      "@@ -1 +1 @@",
      "-a",
      "+b",
    ].join("\n");
    // "fn a() {}" has no prefix at all and is dropped; the blank line counts as context
    const files = parseUnifiedDiff(text.replace("fn a() {}", " fn a() {}"));
    expect(files.map((f) => f.path)).toEqual(["x.rs", "y.rs"]);
    expect(files[0]?.stat).toEqual({ added: 1, removed: 1 });
    expect(files[0]?.lines.filter((l) => l.kind === "ctx")).toHaveLength(2);
    expect(files[1]?.stat).toEqual({ added: 1, removed: 1 });
  });

  it("handles CRLF text and the truncation marker", () => {
    const files = parseUnifiedDiff("--- a/z\r\n+++ b/z\r\n@@ -1 +1 @@\r\n-a\r\n+b\r\n... [diff truncated]\r\n");
    expect(files[0]?.truncated).toBe(true);
  });
});
