import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { GENERIC_STEPS, GUIDES } from "./guides.ts";

type Provider = { id: string; tier: string; auth: string; signupUrl?: string; mediaOnly?: boolean; description?: string };
const catalog: Provider[] = JSON.parse(
  readFileSync(fileURLToPath(new URL("../../../../../../catalog/providers.json", import.meta.url)), "utf8"),
);
const byId = new Map(catalog.map((p) => [p.id, p]));

describe("setup guides", () => {
  it("only guide providers of the catalog, each in English and Turkish", () => {
    for (const [id, g] of Object.entries(GUIDES)) {
      expect(byId.has(id), id).toBe(true);
      for (const pair of [g.gets, ...(g.steps ?? []), ...(g.advanced ? [g.advanced] : [])]) {
        expect(pair[0].length, id).toBeGreaterThan(0);
        expect(pair[1].length, id).toBeGreaterThan(0);
        expect(pair[1]).not.toBe(pair[0]);
      }
    }
    expect(GENERIC_STEPS.length).toBeGreaterThan(0);
  });

  it("never promise free models from a provider the catalog lists as paid", () => {
    for (const [id, g] of Object.entries(GUIDES)) {
      if (byId.get(id)?.tier === "paid") {
        const text = [g.gets, ...(g.steps ?? [])].flat().join(" ");
        expect(text, id).not.toMatch(/\bfree\b|ücretsiz/iu);
      }
    }
  });

  it("has no Requesty guide or ranking now that Requesty is a paid gateway", () => {
    expect(byId.get("requesty")?.tier).toBe("paid");
    expect(GUIDES.requesty).toBeUndefined();
  });

  it("says plainly that a media-only provider has no chat models", () => {
    const media = catalog.filter((p) => p.mediaOnly);
    expect(media.map((p) => p.id).toSorted()).toEqual(["elevenlabs", "fal", "replicate", "runway"]);
    for (const p of media) {
      expect(p.auth).toBe("api_key");
      expect(p.signupUrl, p.id).toMatch(/^https:\/\//u);
      expect(p.description, p.id).toMatch(/No chat models\./u);
      // a free media provider shows up in the wizard's free list: its guide must say what it is for
      if (p.tier === "free") {
        expect(GUIDES[p.id]?.gets[0], p.id).toMatch(/No chat models\./u);
        expect(GUIDES[p.id]?.gets[1], p.id).toMatch(/Sohbet modeli yok\./u);
      }
    }
  });
});
