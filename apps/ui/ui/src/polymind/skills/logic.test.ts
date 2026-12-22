import { describe, expect, it } from "vitest";
import { installFacts, installNotes, looksLikeGitSource, unsupportedGitSource } from "./logic.ts";

const entry = { displayName: "Sales", name: "sales", kind: "git" as const, url: "https://github.com/o/r", collection: "Bundled", skills: 3, commands: 2, mcpServers: ["crm"], license: "MIT", version: "1.0.0" };

describe("installFacts", () => {
  it("lists what a catalog install adds", () => {
    const f = installFacts(entry);
    expect(f).toMatchObject({ name: "Sales", remote: true, source: "https://github.com/o/r", skills: 3, commands: 2, mcpServers: ["crm"] });
  });
  it("uses the collection as source for bundled entries and tolerates missing counts", () => {
    const f = installFacts({ ...entry, kind: "local", url: null, skills: null, commands: null, mcpServers: null });
    expect(f.remote).toBe(false);
    expect(f.source).toBe("Bundled");
    expect(f.skills).toBeNull();
    expect(f.mcpServers).toEqual([]);
  });
});

describe("looksLikeGitSource", () => {
  it("separates git sources from folders", () => {
    expect(looksLikeGitSource("https://github.com/o/r")).toBe(true);
    expect(looksLikeGitSource("owner/repo")).toBe(true);
    expect(looksLikeGitSource("~/skills/my-skill")).toBe(false);
    expect(looksLikeGitSource("/Users/me/skills")).toBe(false);
  });
  it("keeps relative folders as folders, like the gateway does", () => {
    expect(looksLikeGitSource("./my-skill")).toBe(false);
    expect(looksLikeGitSource("../x")).toBe(false);
    expect(looksLikeGitSource("a/b/c")).toBe(false);
    expect(looksLikeGitSource("C:\\skills\\x")).toBe(false);
    expect(looksLikeGitSource(" owner/repo.git ")).toBe(true);
    expect(looksLikeGitSource("my-org/.github")).toBe(false);
  });
});

describe("installNotes", () => {
  it("reports MCP servers and ignored hooks", () => {
    expect(installNotes({ mcpServers: ["crm", "mail"], hooksIgnored: ["PreToolUse"] })).toEqual({ mcpServers: ["crm", "mail"], hooksIgnored: true });
    expect(installNotes({ mcpServers: [], hooksIgnored: [] })).toEqual({ mcpServers: [], hooksIgnored: false });
  });
});

describe("unsupportedGitSource", () => {
  it("catches links the gateway will not download from", () => {
    for (const v of ["http://example.com/a/b", "ssh://git@github.com/a/b", "git@github.com:a/b.git", "file:///tmp/x", "git://host/a"]) {
      expect(unsupportedGitSource(v), v).toBe(true);
    }
  });
  it("lets https links, GitHub shorthand and folders through", () => {
    for (const v of ["https://github.com/o/r", "owner/repo", "~/skills/x", "./x", "C:\\skills\\x", "/Users/me/my@skills"]) {
      expect(unsupportedGitSource(v), v).toBe(false);
    }
  });
});
