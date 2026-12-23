import { describe, expect, it } from "vitest";
import {
  ancestors,
  applyHunk,
  basename,
  countDiffLines,
  createTermFeed,
  crumbs,
  dirname,
  diskAction,
  entryNameProblem,
  extname,
  folderStatuses,
  formatAgentQuote,
  formatSize,
  fuzzyFilter,
  fuzzyScore,
  ideTabId,
  isImagePath,
  isValidEntryName,
  languageLabel,
  lineDiffCounts,
  movedPath,
  normalizeLinkedPath,
  parseSideTab,
  parseTrashList,
  restoreActiveTerminal,
  restoreTerminalTitles,
  parseUnifiedDiff,
  reverseApplyDiff,
  revertHunk,
  stepIndex,
  tabLabels,
  type Hunk,
} from "./logic.ts";
import { serverErrorText } from "./i18n.ts";

const DIFF = [
  "diff --git a/a.ts b/a.ts",
  "--- a/a.ts",
  "+++ b/a.ts",
  "@@ -1,4 +1,4 @@",
  " one",
  "-two",
  "+TWO",
  " three",
  " four",
  "@@ -9,3 +9,4 @@ fn",
  " nine",
  " ten",
  "+eleven",
  " twelve",
].join("\n");

const BASE = ["one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "twelve", ""].join("\n");
const CURRENT = ["one", "TWO", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve", ""].join("\n");

describe("paths", () => {
  it("splits names and folders", () => {
    expect(basename("a/b/c.ts")).toBe("c.ts");
    expect(dirname("a/b/c.ts")).toBe("a/b");
    expect(dirname("c.ts")).toBe("");
    expect(extname("a/b/c.TS")).toBe("ts");
    expect(extname(".gitignore")).toBe("");
    expect(crumbs("a/b/c.ts").map((c) => c.path)).toEqual(["a", "a/b", "a/b/c.ts"]);
    expect(ancestors("a/b/c.ts")).toEqual(["a", "a/b"]);
    expect(ancestors("c.ts")).toEqual([]);
  });
  it("validates entry names", () => {
    expect(isValidEntryName("ok.txt")).toBe(true);
    for (const bad of ["", " ", ".", "..", "a/b", "a\\b", "c:d"]) {
      expect(isValidEntryName(bad)).toBe(false);
    }
  });
  it("normalises linked paths", () => {
    expect(normalizeLinkedPath("src/a.ts:42")).toEqual({ path: "src/a.ts", line: 42 });
    expect(normalizeLinkedPath("./src/a.ts")).toEqual({ path: "src/a.ts", line: null });
    expect(normalizeLinkedPath("/work/proj/src/a.ts:3:9", "/work/proj")).toEqual({ path: "src/a.ts", line: 3 });
    expect(normalizeLinkedPath("C:\\work\\proj\\a.ts", "C:/work/proj")).toEqual({ path: "a.ts", line: null });
    // a link that leaves the project opens nothing
    expect(normalizeLinkedPath("../../etc/hosts")).toEqual({ path: "", line: null });
    expect(normalizeLinkedPath("src/../../x.rs:4")).toEqual({ path: "", line: null });
  });
  it("says why a name is refused", () => {
    expect(entryNameProblem("ok.txt")).toBeNull();
    expect(entryNameProblem("  ")).toBe("empty");
    expect(entryNameProblem("..")).toBe("dots");
    expect(entryNameProblem("a:b")).toBe("chars");
    expect(entryNameProblem("tab\there.txt")).toBe("control");
    expect(entryNameProblem("x".repeat(255))).toBeNull();
    expect(entryNameProblem("x".repeat(256))).toBe("long");
    // bytes, not characters: 128 two-byte letters are 256 bytes
    expect(entryNameProblem("ş".repeat(128))).toBe("long");
  });
  it("labels tabs with the same file name by their folder", () => {
    const l = tabLabels(["src/a/mod.rs", "src/b/mod.rs", "main.rs"]);
    expect(l.get("src/a/mod.rs")).toBe("mod.rs \u00b7 a");
    expect(l.get("src/b/mod.rs")).toBe("mod.rs \u00b7 b");
    expect(l.get("main.rs")).toBe("main.rs");
  });
  it("writes sizes with the locale's decimal mark", () => {
    expect(formatSize(3 * 1024 * 1024 * 0.97)).toBe("2.9 MB");
    expect(formatSize(3 * 1024 * 1024 * 0.97, "tr")).toBe("2,9 MB");
    expect(formatSize(500, "tr")).toBe("500 B");
  });
  it("maps known server errors to UI text and keeps unknown ones", () => {
    expect(serverErrorText("path not found in this project")).toBe("This file or folder is not in the project (any more).");
    expect(serverErrorText("could not create the file: File name too long (os error 63)")).toBe("The name is too long for the disk.");
    expect(serverErrorText("target exists")).toBe("Something with this name already exists.");
    for (const text of [
      "The name contains line breaks or invisible characters. Type it again without them.",
      "Adda satır sonu ya da görünmeyen karakterler var. Adı bunlar olmadan yeniden yazın.",
      "The name contains invisible or text-direction characters. Type it again.",
      "Adda görünmeyen ya da yazı yönünü değiştiren karakterler var. Adı yeniden yazın.",
    ]) {
      expect(serverErrorText(text)).toMatch(/^The name contains line breaks or invisible/);
    }
    expect(serverErrorText("something new")).toBe("something new");
  });
});

describe("languages", () => {
  it("labels by extension and special names", () => {
    expect(languageLabel("x/main.rs")).toBe("Rust");
    expect(languageLabel("a.TSX")).toBe("TypeScript (TSX)");
    expect(languageLabel("Dockerfile")).toBe("Dockerfile");
    expect(languageLabel("notes")).toBe("Plain text");
    expect(languageLabel("q.toml")).toBe("TOML");
    expect(languageLabel("q.sql")).toBe("SQL");
  });
  it("detects images", () => {
    expect(isImagePath("a/logo.PNG")).toBe(true);
    expect(isImagePath("a/logo.svg")).toBe(false);
    expect(isImagePath("a/readme.md")).toBe(false);
  });
});

describe("git colours", () => {
  it("gives a folder the strongest status below it", () => {
    const m = folderStatuses([
      { path: "src/a/x.ts", status: "?" },
      { path: "src/b.ts", status: "M" },
      { path: "docs/d.md", status: "A" },
    ]);
    expect(m.get("src")).toBe("M");
    expect(m.get("src/a")).toBe("?");
    expect(m.get("docs")).toBe("A");
    expect(m.has("")).toBe(false);
  });
});

describe("fuzzy find", () => {
  const files = ["src/app/main.ts", "src/lib/mailer.ts", "README.md", "docs/guide/mapping.md", "Cargo.toml"];
  it("matches subsequences and ranks file-name hits first", () => {
    expect(fuzzyScore("zzz", "src/a.ts")).toBeNull();
    expect(fuzzyFilter("main", files)[0]).toBe("src/app/main.ts");
    expect(fuzzyFilter("rdm", files)).toContain("README.md");
    expect(fuzzyFilter("ma", files).length).toBeGreaterThan(2);
    expect(fuzzyFilter("", files, 3)).toHaveLength(3);
  });
  it("prefers a name match over a path match", () => {
    expect(fuzzyFilter("mail", ["mail/zzz.ts", "src/mailer.ts"])[0]).toBe("src/mailer.ts");
  });
});

describe("unified diff", () => {
  it("parses hunks and counts changes", () => {
    const hunks = parseUnifiedDiff(DIFF);
    expect(hunks).toHaveLength(2);
    expect(hunks[0]).toMatchObject({ oldStart: 1, oldLines: 4, newStart: 1, newLines: 4 });
    expect(hunks[1]!.lines.filter((l) => l.kind === "+").map((l) => l.text)).toEqual(["eleven"]);
    expect(countDiffLines(DIFF)).toEqual({ additions: 2, deletions: 1 });
  });
  it("reverses a whole diff back to the base", () => {
    const r = reverseApplyDiff(CURRENT, DIFF);
    expect(r).toEqual({ ok: true, text: BASE });
  });
  it("reverts one hunk and keeps the other", () => {
    const [first, second] = parseUnifiedDiff(DIFF) as [Hunk, Hunk];
    const a = revertHunk(CURRENT, second);
    expect(a.ok && a.text.includes("eleven")).toBe(false);
    expect(a.ok && a.text.includes("TWO")).toBe(true);
    const b = revertHunk(CURRENT, first);
    expect(b.ok && b.text.includes("two")).toBe(true);
    expect(b.ok && b.text.includes("eleven")).toBe(true);
  });
  it("finds the hunk when earlier edits moved the file", () => {
    const [, second] = parseUnifiedDiff(DIFF) as [Hunk, Hunk];
    const shifted = `extra 1\nextra 2\nextra 3\n${CURRENT}`;
    const r = revertHunk(shifted, second);
    expect(r.ok && r.text.includes("eleven")).toBe(false);
    expect(r.ok && r.text.startsWith("extra 1")).toBe(true);
  });
  it("refuses when the text under the hunk changed", () => {
    const [first] = parseUnifiedDiff(DIFF) as [Hunk];
    const edited = CURRENT.replace("TWO", "something else");
    expect(revertHunk(edited, first)).toEqual({ ok: false, reason: "mismatch" });
  });
  it("re-applies a hunk to the base", () => {
    const [first] = parseUnifiedDiff(DIFF) as [Hunk];
    const r = applyHunk(BASE, first);
    expect(r.ok && r.text.includes("TWO")).toBe(true);
  });
  it("reverses an added file to an empty file and a deleted file's lines back", () => {
    const added = "--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1,2 @@\n+a\n+b";
    expect(reverseApplyDiff("a\nb\n", added)).toEqual({ ok: true, text: "" });
    const removed = "--- a/o.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b";
    expect(reverseApplyDiff("", removed)).toEqual({ ok: true, text: "a\nb\n" });
  });
});

describe("unified diff edge cases", () => {
  it("ignores the empty string after the last line and keeps blank context lines", () => {
    const diff = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -2,4 +2,4 @@ x\n \n impl\n-old\n+new\n }\n";
    const hunks = parseUnifiedDiff(diff);
    expect(hunks).toHaveLength(1);
    expect(hunks[0]!.lines).toHaveLength(5);
    expect(hunks[0]!.lines[0]).toEqual({ kind: " ", text: "" });
    const current = "top\n\nimpl\nnew\n}\n";
    expect(reverseApplyDiff(current, diff)).toEqual({ ok: true, text: "top\n\nimpl\nold\n}\n" });
  });
  it("accepts a blank context line whose space was trimmed", () => {
    const diff = "@@ -1,3 +1,3 @@\n a\n\n-b\n+c\n";
    const h = parseUnifiedDiff(diff)[0]!;
    expect(h.lines.map((l) => l.kind)).toEqual([" ", " ", "-", "+"]);
  });
});

describe("ask the agent", () => {
  it("quotes a selection with path:line", () => {
    const q = formatAgentQuote({ path: "src/a.ts", startLine: 3, endLine: 5, text: "x\ny\nz\n", language: "ts" }, "Please rename x.");
    expect(q).toBe("`src/a.ts:3-5`\n```ts\nx\ny\nz\n```\nPlease rename x.");
  });
  it("uses one line number for one line and a longer fence when the text has fences", () => {
    const q = formatAgentQuote({ path: "a.md", startLine: 7, endLine: 7, text: "```js\nx\n```" });
    expect(q.startsWith("`a.md:7`\n````\n")).toBe(true);
  });
});

describe("lineDiffCounts", () => {
  it("counts an added line, a new file and a changed line", () => {
    expect(lineDiffCounts("a\nb\n", "a\nx\nb\n")).toEqual({ additions: 1, deletions: 0 });
    expect(lineDiffCounts("", "one\ntwo\n")).toEqual({ additions: 2, deletions: 0 });
    expect(lineDiffCounts("a\nb\nc\n", "a\nB\nc\n")).toEqual({ additions: 1, deletions: 1 });
    expect(lineDiffCounts("same\n", "same\n")).toEqual({ additions: 0, deletions: 0 });
    expect(lineDiffCounts("a\nb\n", "")).toEqual({ additions: 0, deletions: 2 });
  });
});

describe("rename retargeting", () => {
  it("moves the renamed file and everything under a renamed folder, nothing else", () => {
    expect(movedPath("src/a.ts", "src/a.ts", "src/b.ts")).toBe("src/b.ts");
    expect(movedPath("src/a/x.ts", "src/a", "src/z")).toBe("src/z/x.ts");
    // a sibling that only shares the prefix stays where it is
    expect(movedPath("src/ab.ts", "src/a", "src/z")).toBe("src/ab.ts");
    expect(movedPath("lib/a.ts", "src/a.ts", "src/b.ts")).toBe("lib/a.ts");
  });

  it("builds tab ids from kind, source and path", () => {
    expect(ideTabId({ kind: "file", path: "a/b.ts" })).toBe("file:a/b.ts");
    expect(ideTabId({ kind: "diff", path: "git", source: "git" })).toBe("diff:git:git");
    expect(ideTabId({ kind: "merge", path: "x.ts" })).toBe("merge:x.ts");
    // a tab id recomputed after a rename never keeps a piece of the old path
    const renamed = { kind: "diff" as const, source: "git", path: movedPath("git", "git", "repo") };
    expect(ideTabId(renamed)).toBe("diff:git:repo");
  });
});

describe("stepIndex", () => {
  it("stays inside the list and at 0 for an empty one", () => {
    expect(stepIndex(0, 1, 0)).toBe(0);
    expect(stepIndex(0, -1, 0)).toBe(0);
    expect(stepIndex(0, -1, 3)).toBe(0);
    expect(stepIndex(2, 1, 3)).toBe(2);
    expect(stepIndex(-1, 1, 3)).toBe(0);
    expect(stepIndex(1, 1, 3)).toBe(2);
  });
});

describe("diskAction", () => {
  const open = (hash: string, dirty = false, conflict: { currentHash: string } | null = null) => ({ hash, dirty, conflict });

  it("leaves an unchanged file alone", () => {
    expect(diskAction(open("a"), { exists: true, hash: "a" })).toBe("none");
    expect(diskAction(open("a"), { exists: true })).toBe("none");
  });

  it("reloads a clean tab and flags a dirty one when the file changed", () => {
    expect(diskAction(open("a"), { exists: true, hash: "b" })).toBe("reload");
    expect(diskAction(open("a", true), { exists: true, hash: "b" })).toBe("conflict");
    // already flagged at that hash: no repeat
    expect(diskAction(open("a", true, { currentHash: "b" }), { exists: true, hash: "b" })).toBe("none");
    // changed once more: flag the new hash
    expect(diskAction(open("a", true, { currentHash: "b" }), { exists: true, hash: "c" })).toBe("conflict");
  });

  it("reports a deleted file once, also over an older change warning", () => {
    expect(diskAction(open("a"), { exists: false })).toBe("gone");
    expect(diskAction(open("a", true, { currentHash: "b" }), { exists: false })).toBe("gone");
    expect(diskAction(open("a", false, { currentHash: "" }), { exists: false })).toBe("none");
  });

  it("does not warn again after Keep mine on a deleted file", () => {
    expect(diskAction(open("", true), { exists: false })).toBe("none");
    // it came back meanwhile: the kept text differs from it
    expect(diskAction(open("", true), { exists: true, hash: "x" })).toBe("conflict");
  });

  it("clears the warning when the file is back to what the tab holds", () => {
    expect(diskAction(open("a", true, { currentHash: "" }), { exists: true, hash: "a" })).toBe("clear");
    expect(diskAction(open("a", true, { currentHash: "b" }), { exists: true, hash: "a" })).toBe("clear");
  });
});

describe("createTermFeed", () => {
  const feed = () => {
    const out: string[] = [];
    return { out, f: createTermFeed<string>((c) => out.push(c)) };
  };

  it("holds live output until the replay and drops what the replay already has", () => {
    const { out, f } = feed();
    f.push(2, "b");
    f.push(3, "c");
    expect(out).toEqual([]);
    expect(f.synced()).toBe(false);
    f.replay(2, "ab");
    expect(out).toEqual(["ab", "c"]);
    f.push(3, "c");
    f.push(4, "d");
    expect(out).toEqual(["ab", "c", "d"]);
  });

  it("keeps the first prompt of a new terminal printed before its id was known", () => {
    const { out, f } = feed();
    // seq 1 went out before the panel knew the terminal: only the replay has it
    f.replay(1, "$ ");
    f.push(2, "ls");
    expect(out).toEqual(["$ ", "ls"]);
  });

  it("writes everything held when the replay failed, and replays only once", () => {
    const { out, f } = feed();
    f.push(5, "x");
    f.push(null, "[ended]");
    f.replay(null, null);
    expect(out).toEqual(["x", "[ended]"]);
    f.replay(9, "late");
    expect(out).toEqual(["x", "[ended]"]);
  });

  it("writes chunks without a seq as they come", () => {
    const { out, f } = feed();
    f.replay(0, null);
    f.push(null, "a");
    f.push(null, "a");
    expect(out).toEqual(["a", "a"]);
  });
});

describe("parseTrashList (S2-53)", () => {
  it("keeps valid rows, newest first, and reads folders", () => {
    const rows = parseTrashList({
      items: [
        { trashId: "a", path: "old.txt", deletedAtMs: 10, kind: "file" },
        { trashId: "b", path: "dir", deletedAtMs: 20, kind: "directory" },
        { trashId: "", path: "x" },
        { trashId: "c" },
        { trashId: "d", path: "no-time.txt", deletedAtMs: "soon" },
      ],
    });
    expect(rows).toEqual([
      { trashId: "b", path: "dir", deletedAtMs: 20, kind: "directory" },
      { trashId: "a", path: "old.txt", deletedAtMs: 10, kind: "file" },
      { trashId: "d", path: "no-time.txt", deletedAtMs: null, kind: "file" },
    ]);
  });
  it("gives an empty list for odd answers", () => {
    expect(parseTrashList(null)).toEqual([]);
    expect(parseTrashList({ items: "x" })).toEqual([]);
  });
});

describe("panel state after a reload (S2-58)", () => {
  it("reads only known side tabs", () => {
    expect(parseSideTab("changes")).toBe("changes");
    expect(parseSideTab("search")).toBe("search");
    expect(parseSideTab("trash")).toBeNull();
    expect(parseSideTab(null)).toBeNull();
  });
  it("shows the terminal that was active when it still runs", () => {
    expect(restoreActiveTerminal(["a", "b", "c"], "b")).toBe("b");
    expect(restoreActiveTerminal(["a", "c"], "b")).toBe("a");
    expect(restoreActiveTerminal([], "b")).toBeNull();
    expect(restoreActiveTerminal(["a"], null)).toBe("a");
  });
});

describe("terminal tab names after a reload (S2-58)", () => {
  it("keeps saved names and numbers new ones after the highest", () => {
    const r = restoreTerminalTitles(
      [{ id: "a", shell: "zsh" }, { id: "b", shell: "zsh" }, { id: "c", shell: "bash" }],
      { a: "zsh 2", b: "zsh 5" },
    );
    expect(r.list).toEqual([{ id: "a", title: "zsh 2" }, { id: "b", title: "zsh 5" }, { id: "c", title: "bash 6" }]);
    expect(r.counter).toBe(6);
  });
  it("numbers from 1 with nothing saved", () => {
    expect(restoreTerminalTitles([{ id: "a", shell: "zsh" }], null)).toEqual({ list: [{ id: "a", title: "zsh 1" }], counter: 1 });
  });
});

describe("fuzzy find with Turkish letters", () => {
  it("finds a file whichever i was typed", () => {
    expect(fuzzyFilter("istanbul", ["notlar/İstanbul.md"])).toHaveLength(1);
    expect(fuzzyFilter("İNDEX", ["src/index.ts"])).toHaveLength(1);
    expect(fuzzyFilter("ısı", ["ISI.txt"])).toHaveLength(1);
  });
});
