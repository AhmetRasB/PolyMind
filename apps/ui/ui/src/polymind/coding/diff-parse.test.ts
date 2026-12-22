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

  it("reads git's quoted paths back as UTF-8", () => {
    const text = [
      'diff --git "a/caf\\303\\251 \\"x\\".txt" "b/caf\\303\\251 \\"x\\".txt"',
      '--- "a/caf\\303\\251 \\"x\\".txt"',
      '+++ "b/caf\\303\\251 \\"x\\".txt"',
      "@@ -1 +1 @@",
      "-a",
      "+b",
      "diff --git a/plain name.md b/plain name.md",
      "--- a/plain name.md",
      "+++ b/plain name.md",
      "@@ -1 +1 @@",
      "-c",
      "+d",
    ].join("\n");
    expect(parseUnifiedDiff(text).map((f) => [f.path, f.oldPath])).toEqual([
      ['café "x".txt', undefined],
      ["plain name.md", undefined],
    ]);
    const unicode = parseUnifiedDiff('--- "a/\\360\\237\\232\\200.txt"\n+++ "b/\\360\\237\\232\\200.txt"\n@@ -1 +1 @@\n-a\n+b');
    expect(unicode[0]?.path).toBe("\u{1F680}.txt");
    // a rename between quoted and plain names, and a diff -u date after a tab
    const renamed = parseUnifiedDiff('--- a/old.txt\t2026-01-01 10:00\n+++ "b/\\304\\237.txt"\n@@ -1 +1 @@\n-a\n+b');
    expect(renamed[0]).toMatchObject({ path: "\u011f.txt", oldPath: "old.txt" });
  });

  it("starts the next file even when a hunk's line counts are too large", () => {
    const text = ["--- a/one", "+++ b/one", "@@ -1,5 +1,5 @@", "-x", "+y", "--- a/two", "+++ b/two", "@@ -1 +1 @@", "-p", "+q"].join("\n");
    const files = parseUnifiedDiff(text);
    expect(files.map((f) => f.path)).toEqual(["one", "two"]);
    expect(files.map((f) => f.stat)).toEqual([
      { added: 1, removed: 1 },
      { added: 1, removed: 1 },
    ]);
  });

  it("keeps a real '-- x' / '++ y' pair at the end of a correct hunk", () => {
    const text = ["--- a/q.sql", "+++ b/q.sql", "@@ -1,2 +1,2 @@", " select 1;", "--- old comment", "+++ new comment", "@@ -9 +9 @@", "-a", "+b"].join("\n");
    const files = parseUnifiedDiff(text);
    expect(files).toHaveLength(1);
    expect(files[0]?.lines.filter((l) => l.kind === "del").map((l) => l.text)).toEqual(["-- old comment", "a"]);
    expect(files[0]?.lines.filter((l) => l.kind === "add").map((l) => l.text)).toEqual(["++ new comment", "b"]);
  });
});
