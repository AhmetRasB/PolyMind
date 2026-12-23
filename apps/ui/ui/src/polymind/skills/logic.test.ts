import { describe, expect, it } from "vitest";
import { catalogMatches, githubShorthandUrl, installFacts, installNotes, installOrReplace, looksLikeGitSource, skillErrorCode, unsupportedGitSource } from "./logic.ts";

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

describe("catalogMatches", () => {
  const e = { name: "sales", displayName: "Sales", description: "Prospecting and İstanbul pipeline reviews", category: "business" };
  it("filters by every word, case-insensitively, Turkish capitals too", () => {
    expect(catalogMatches(e, "")).toBe(true);
    expect(catalogMatches(e, "SALES")).toBe(true);
    expect(catalogMatches(e, "pipeline sales")).toBe(true);
    expect(catalogMatches(e, "istanbul")).toBe(true);
    expect(catalogMatches(e, "zzzz")).toBe(false);
    expect(catalogMatches(e, "sales zzzz")).toBe(false);
  });
});

describe("skill errors and sources", () => {
  it("reads stable codes and known engine messages", () => {
    expect(skillErrorCode({ details: { code: "folder_not_found" } })).toBe("folder_not_found");
    expect(skillErrorCode(new Error("invalid: no skills (SKILL.md), commands or MCP servers found in this folder"))).toBe("no_content");
    expect(skillErrorCode(new Error("io: No such file or directory (os error 2)"))).toBe("busy");
    expect(skillErrorCode(new Error("something else"))).toBeNull();
  });
  it("names the GitHub download behind owner/repo", () => {
    expect(githubShorthandUrl("skills/my-skill")).toBe("https://github.com/skills/my-skill");
    expect(githubShorthandUrl("https://github.com/o/r")).toBeNull();
    expect(githubShorthandUrl("/Users/me/skills/x")).toBeNull();
  });
  it("tells a user-added marketplace from the bundled catalog", () => {
    expect(installFacts({ ...entry, kind: "local", origin: "folder" }).bundled).toBe(false);
    expect(installFacts({ ...entry, kind: "local" }).bundled).toBe(true);
  });
});

describe("install refusals", () => {
  const taken = Object.assign(new Error("a plugin named 'crm' is already installed from another source; remove it first or replace it"), { details: { code: "NAME_TAKEN" } });
  it("asks before replacing a plugin of the same name and sends the install again", async () => {
    const sent: boolean[] = [];
    const run = (replace: boolean) => {
      sent.push(replace);
      return replace ? Promise.resolve("ok") : Promise.reject(taken);
    };
    const asked: (string | null)[] = [];
    const answer = (yes: boolean) => (name: string | null) => {
      asked.push(name);
      return Promise.resolve(yes);
    };
    expect(await installOrReplace(run, answer(false))).toBeNull();
    expect(sent).toEqual([false]);
    expect(await installOrReplace(run, answer(true))).toBe("ok");
    expect(sent).toEqual([false, false, true]);
    expect(asked).toEqual(["crm", "crm"]);
  });
  it("does not ask for any other refusal", async () => {
    const ask = () => Promise.reject(new Error("asked"));
    await expect(installOrReplace(() => Promise.reject(new Error("git clone failed")), ask)).rejects.toThrow("git clone failed");
    expect(await installOrReplace(() => Promise.resolve(1), ask)).toBe(1);
  });
  it("knows a taken name and a name that is too long", () => {
    expect(skillErrorCode(Object.assign(new Error("x"), { details: { code: "NAME_TAKEN" } }))).toBe("name_taken");
    expect(skillErrorCode(new Error("File name too long (os error 63)"))).toBe("name_too_long");
    expect(skillErrorCode(new Error("File name too long (os error 36)"))).toBe("name_too_long");
  });
});
