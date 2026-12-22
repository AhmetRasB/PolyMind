import { describe, expect, it } from "vitest";
import { filterCommandPaletteItems } from "../../components/command-palette-catalog-search.ts";

const search = (query: string) =>
  filterCommandPaletteItems({
    query,
    includeSlashCommands: false,
    catalogItems: [],
    desktopAvailable: false,
    custodianAvailable: false,
  });

describe("command palette reaches Polymind's pages", () => {
  it("finds Council, Usage and Dashboard", () => {
    for (const [query, action] of [
      ["council", "nav:council"],
      ["usage", "nav:usage"],
      ["dashboard", "nav:dashboards"],
      ["worktree", "nav:worktrees"],
    ] as const) {
      const { named, more } = search(query);
      expect([...named, ...more].map((item) => item.action), query).toContain(action);
    }
  });

  it("lists Skills & plugins once", () => {
    const { named } = search("");
    expect(named.filter((item) => item.action === "nav:plugins")).toHaveLength(0);
    const plugins = search("plugins");
    expect([...plugins.named, ...plugins.more].map((item) => item.action)).toContain("nav:skill-packs");
  });
});
