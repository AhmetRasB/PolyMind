import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { categoryLabel, ENTRY_TR, entryDescription, paramHint, paramLabel } from "./catalog-text.ts";

type Entry = { id: string; description: string; category: string; params: Record<string, string> };
const catalog: Entry[] = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../../../catalog/mcp.json", import.meta.url)), "utf8"),
);

describe("marketplace texts", () => {
  it("has a Turkish line for every catalog entry and none for removed ones", () => {
    const ids = catalog.map((e) => e.id).toSorted();
    expect(Object.keys(ENTRY_TR).toSorted()).toEqual(ids);
  });
  it("every category slug of the catalog has a translated label", () => {
    for (const slug of new Set(catalog.map((e) => e.category))) {
      expect(categoryLabel(slug, "tr")).not.toBe(slug);
      expect(categoryLabel(slug, "en")).toMatch(/^[A-Z]/u);
    }
    expect(categoryLabel("computer-use", "tr")).toBe("Bilgisayar kullanımı");
    expect(categoryLabel("some-new-slug", "en")).toBe("Some new slug");
  });
  it("uses the catalog text in English and when Turkish is missing", () => {
    expect(entryDescription({ id: "git", description: "Inspect git." }, "en")).toBe("Inspect git.");
    expect(entryDescription({ id: "git", description: "Inspect git." }, "tr")).toBe(ENTRY_TR.git);
    expect(entryDescription({ id: "unknown", description: "Plain." }, "tr")).toBe("Plain.");
  });
  it("labels every catalog parameter without showing the raw KEY_NAME", () => {
    for (const e of catalog) {
      for (const [name, description] of Object.entries(e.params)) {
        for (const lang of ["en", "tr"] as const) {
          const label = paramLabel({ name }, lang);
          expect(label, `${e.id}.${name}`).not.toMatch(/_/u);
          expect(label).not.toBe(name);
          expect(paramHint({ name, description }, lang).length).toBeGreaterThan(0);
        }
      }
    }
  });
  it("humanises unknown names and prefers a label from the catalog", () => {
    expect(paramLabel({ name: "BACKUP_DIR" }, "en")).toBe("Backup folder");
    expect(paramLabel({ name: "BACKUP_DIR" }, "tr")).toBe("Backup klasör");
    expect(paramLabel({ name: "ROOT_DIR", label: "Pick a folder" }, "en")).toBe("Pick a folder");
    expect(paramLabel({ name: "ROOT_DIR" }, "tr")).toBe("Klasör");
    expect(paramHint({ name: "X", description: "(optional) JSON file" }, "en")).toBe("JSON file");
  });
});
