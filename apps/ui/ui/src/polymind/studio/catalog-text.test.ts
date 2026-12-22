import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { categoryLabel, ENTRY_TR, entryDescription, entryName, paramHint, paramLabel, replacesLabel } from "./catalog-text.ts";

type Entry = { id: string; description: string; category: string; params: Record<string, string>; replaces: string | null };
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
  it("shows no English phrase in the Turkish \"alternative to\" line", () => {
    for (const e of catalog) {
      if (e.replaces) {
        expect(replacesLabel(e.replaces, "tr"), e.id).not.toMatch(/\b(services|hosted|APIs|cloud)\b/u);
        expect(replacesLabel(e.replaces, "en")).toBe(e.replaces);
      }
    }
    expect(replacesLabel("Perplexity / hosted search APIs", "tr")).toBe("Perplexity / barındırılan arama API'leri");
  });
  it("carries no pricing words in the catalogs", () => {
    const words = /\b(pric\w*|credits?|billing|paid|pay per use|free tier|subscription|purchased?)\b/iu;
    for (const file of ["mcp.json", "media.json"]) {
      const text = readFileSync(fileURLToPath(new URL(`../../../../../../catalog/${file}`, import.meta.url)), "utf8");
      const values: string[] = [];
      JSON.parse(text, (key, value: unknown) => {
        if (typeof value === "string" && key !== "model" && key !== "id" && key !== "homepage") {
          values.push(value);
        }
        return value;
      });
      for (const v of values) {
        expect(v, file).not.toMatch(words);
      }
      expect(text, file).not.toMatch(/"priceHint"/u);
    }
  });
});

describe("entryName", () => {
  it("translates the note in brackets in Turkish and keeps the product name", () => {
    expect(entryName("Freefall (computer use)", "tr")).toBe("Freefall (bilgisayar kullanımı)");
    expect(entryName("Everything (test server)", "tr")).toBe("Everything (test sunucusu)");
    expect(entryName("Freefall (computer use)", "en")).toBe("Freefall (computer use)");
    expect(entryName("Brave (Search)", "tr")).toBe("Brave (Search)");
  });
});
