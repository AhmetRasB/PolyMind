// S2-15: the command palette folds Turkish capitals, so an upper-case "I" still finds an English page name.
import { describe, expect, it } from "vitest";
import { filterCommandPaletteItems } from "./command-palette-catalog-search.ts";

const actions = (query: string, catalogItems: Parameters<typeof filterCommandPaletteItems>[0]["catalogItems"] = []) => {
  const { named, more } = filterCommandPaletteItems({
    query,
    includeSlashCommands: false,
    catalogItems,
    desktopAvailable: false,
    custodianAvailable: false,
  });
  return [...named, ...more].map((item) => item.action);
};

describe("command palette search folding", () => {
  it("finds a page typed in capitals with a dotted or dotless I", () => {
    expect(actions("COUNCIL")).toContain("nav:council");
    expect(actions("councıl")).toContain("nav:council");
  });

  it("finds a Turkish catalog entry whatever the case of İ", () => {
    const item = { id: "x", label: "İstanbul notları", icon: "book", category: "navigation", action: "nav:x" } as const;
    expect(actions("istanbul", [item as never])).toContain("nav:x");
    expect(actions("İSTANBUL", [item as never])).toContain("nav:x");
  });
});
