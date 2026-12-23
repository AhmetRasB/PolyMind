import { describe, expect, it } from "vitest";
import {
  addTarget,
  excerpt,
  highlightParts,
  importable,
  importFormatForFile,
  importTooLarge,
  MAX_IMPORT_CHARS,
  invalidJsonImport,
  keyKind,
  memoryCount,
  offCount,
  parseScope,
  scopeParams,
  sortOptions,
  validScope,
  type ImportItem,
  type MemoryEntry,
  type MemoryOverview,
  type ProjectScope,
  type WebOption,
} from "./logic.ts";
import { allMemoryStrings } from "./strings.ts";

const overview: MemoryOverview = {
  available: true,
  personal: { count: 2, active: 2, enabled: true },
  projects: [{ key: "/w/acme", id: "p1", name: "Acme", path: "/w/acme", known: true, count: 3, active: 3, enabled: true, instructions: [] }],
  total: 5,
  revision: "r",
};

describe("scopes", () => {
  it("parses and builds request params", () => {
    expect(parseScope("all")).toEqual({ scope: "all", projectKey: null });
    expect(parseScope("personal")).toEqual({ scope: "personal", projectKey: null });
    expect(parseScope("project:/w/acme")).toEqual({ scope: "project", projectKey: "/w/acme" });
    expect(parseScope("project:")).toEqual({ scope: "all", projectKey: null });
    expect(scopeParams("project:/w/acme")).toEqual({ scope: "project", projectKey: "/w/acme" });
    expect(scopeParams("personal")).toEqual({ scope: "personal" });
    expect(scopeParams("garbage")).toEqual({ scope: "all" });
  });

  it("falls back to all for a project that disappeared", () => {
    expect(validScope("project:/w/acme", overview)).toBe("project:/w/acme");
    expect(validScope("project:/gone", overview)).toBe("all");
    expect(validScope("personal", overview)).toBe("personal");
    expect(validScope("project:/w/acme", null)).toBe("all");
  });

  it("counts per scope", () => {
    expect(memoryCount(overview, "all")).toBe(5);
    expect(memoryCount(overview, "personal")).toBe(2);
    expect(memoryCount(overview, "project:/w/acme")).toBe(3);
    expect(memoryCount(null, "all")).toBe(0);
  });

  it("saves new memories only to personal or a known project", () => {
    const withOrphan: MemoryOverview = {
      ...overview,
      projects: [...overview.projects, { ...(overview.projects[0] as ProjectScope), key: "/old/x", id: null, name: "x", known: false }],
    };
    expect(addTarget("all", withOrphan)).toBe("personal");
    expect(addTarget("personal", withOrphan)).toBe("personal");
    expect(addTarget("project:/w/acme", withOrphan)).toBe("project:/w/acme");
    expect(addTarget("project:/old/x", withOrphan)).toBe("personal");
    expect(addTarget("project:/gone", withOrphan)).toBe("personal");
    expect(addTarget("project:/w/acme", null)).toBe("personal");
  });

  it("counts memories that are not used", () => {
    const m = (active: boolean) => ({ active }) as MemoryEntry;
    expect(offCount([m(true), m(false), m(false)])).toBe(2);
  });
});

describe("highlightParts", () => {
  it("marks every word case-insensitively and merges overlaps", () => {
    expect(highlightParts("Uses PNPM and vite", "pnpm VITE")).toEqual([
      { text: "Uses ", hit: false },
      { text: "PNPM", hit: true },
      { text: " and ", hit: false },
      { text: "vite", hit: true },
    ]);
    expect(highlightParts("abcd", "abc bcd")).toEqual([{ text: "abcd", hit: true }]);
  });
  it("finds Turkish dotted capitals and keeps the original text around them", () => {
    expect(highlightParts("İstanbul'da çay", "istanbul")).toEqual([
      { text: "İstanbul", hit: true },
      { text: "'da çay", hit: false },
    ]);
    // a character whose lower case is longer no longer turns highlighting off for the rest of the text
    expect(highlightParts("İzmir ve Ankara", "ankara")).toEqual([
      { text: "İzmir ve ", hit: false },
      { text: "Ankara", hit: true },
    ]);
    expect(highlightParts("KİTAP", "İTA")).toEqual([
      { text: "K", hit: false },
      { text: "İTA", hit: true },
      { text: "P", hit: false },
    ]);
  });
  it("keeps emoji whole", () => {
    const parts = highlightParts("I 😀 like tea", "tea");
    expect(parts.map((p) => p.text).join("")).toBe("I 😀 like tea");
    expect(parts.at(-1)).toEqual({ text: "tea", hit: true });
  });
  it("returns the text unchanged without a query", () => {
    expect(highlightParts("hello", "  ")).toEqual([{ text: "hello", hit: false }]);
    expect(highlightParts("", "x")).toEqual([{ text: "", hit: false }]);
  });
});

describe("excerpt", () => {
  it("keeps short text and cuts long text around the match", () => {
    expect(excerpt("short  text", "x")).toBe("short text");
    const long = `${"a ".repeat(400)}needle ${"b ".repeat(400)}`;
    const e = excerpt(long, "needle", 120);
    expect(e).toContain("needle");
    expect(e.length).toBeLessThan(140);
    expect(e.startsWith("…")).toBe(true);
  });
  it("finds the match after Turkish capitals and never cuts an emoji in half", () => {
    const long = `${"İ".repeat(300)} needle ${"b ".repeat(300)}`;
    expect(excerpt(long, "needle", 120)).toContain("needle");
    const emoji = "😀".repeat(200);
    for (const max of [9, 10, 11]) {
      const e = excerpt(emoji, "x", max);
      expect(e.replace(/…/g, "")).toMatch(/^(?:😀)+$/u);
    }
  });
});

describe("import helpers", () => {
  it("guesses a format from the file name", () => {
    expect(importFormatForFile("Memories.JSON")).toBe("json");
    expect(importFormatForFile("notes.md")).toBe("text");
    expect(importFormatForFile("notes.txt")).toBe("text");
    expect(importFormatForFile("export.zip")).toBe("auto");
  });
  it("rejects broken JSON only when JSON was chosen", () => {
    expect(invalidJsonImport("json", "[1, 2")).toBe(true);
    expect(invalidJsonImport("json", ' ["a", "b"] ')).toBe(false);
    // automatic mode leaves text that merely starts like JSON to the server, which falls back to text
    expect(invalidJsonImport("auto", "[[Obsidian note]] I like tea")).toBe(false);
    expect(invalidJsonImport("auto", "[1] first fact")).toBe(false);
    expect(invalidJsonImport("text", "{not json}")).toBe(false);
  });

  it("flags text over the gateway's import limit, counted in characters", () => {
    expect(importTooLarge("short")).toBe(false);
    expect(importTooLarge("a".repeat(MAX_IMPORT_CHARS))).toBe(false);
    expect(importTooLarge("a".repeat(MAX_IMPORT_CHARS + 1))).toBe(true);
    // emoji are two UTF-16 units but one character for the gateway
    expect(importTooLarge("😀".repeat(MAX_IMPORT_CHARS / 2 + 10))).toBe(false);
    expect(importTooLarge("😀".repeat(MAX_IMPORT_CHARS + 1))).toBe(true);
  });

  it("keeps only new, ticked, non-empty items", () => {
    const item = (index: number, status: ImportItem["status"], content = "x"): ImportItem => ({
      index,
      content,
      tags: [],
      scope: "personal",
      projectKey: null,
      projectName: null,
      status,
      note: "",
    });
    const list = [item(0, "new"), item(1, "duplicate"), item(2, "new"), item(3, "tooLong"), item(4, "new", "  ")];
    expect(importable(list, new Set([2])).map((i) => i.index)).toEqual([0]);
  });
});

describe("web search options", () => {
  const opt = (name: string, requiresKey: string | null, keyOptional = false): WebOption => ({
    id: name.toLowerCase(),
    name,
    description: "",
    requiresKey,
    keyOptional,
    requires: [],
    tags: [],
    homepage: null,
    installed: false,
  });
  it("classifies and orders by key requirement", () => {
    expect(keyKind(opt("A", null))).toBe("none");
    expect(keyKind(opt("A", null, true))).toBe("optional");
    expect(keyKind(opt("A", "KEY"))).toBe("required");
    expect(sortOptions([opt("Z", "K"), opt("B", null, true), opt("M", null), opt("A", null)]).map((o) => o.name)).toEqual(["A", "M", "B", "Z"]);
  });
});

describe("strings", () => {
  it("has English and Turkish text for every key with matching placeholders", () => {
    for (const [key, [en, tr]] of allMemoryStrings()) {
      expect(en.length, key).toBeGreaterThan(0);
      expect(tr.length, key).toBeGreaterThan(0);
      const holes = (s: string) => [...s.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
      expect(holes(tr), key).toEqual(holes(en));
    }
  });
});

describe("highlightParts with a dotless i", () => {
  it("marks what the search found", () => {
    expect(highlightParts("ISI ölçümü", "ısı")).toEqual([
      { text: "ISI", hit: true },
      { text: " ölçümü", hit: false },
    ]);
  });
});
