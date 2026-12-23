import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "tr" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { providerDescription } from "./provider-text.ts";

const keep = (text: string | null | undefined) => text?.trim() || null;

describe("Studio-only provider descriptions (S2-127)", () => {
  // the English text as catalog/providers.json sends it
  const en: Record<string, string> = {
    fal: "Image and video models for Studio. No chat models.",
    replicate: "Image, video and music models for Studio. No chat models.",
    runway: "Video models for Studio. No chat models.",
    elevenlabs: "Speech, transcription and music models for Studio, Talk and Meetings. No chat models.",
  };
  it("reads Turkish for each media-only provider", () => {
    locale.value = "tr";
    for (const [id, text] of Object.entries(en)) {
      const tr = providerDescription(id, text, keep);
      expect(tr, id).not.toBe(text);
      expect(tr, id).toContain("Sohbet modeli yok.");
    }
  });
  it("keeps the English text in English", () => {
    locale.value = "en";
    expect(providerDescription("fal", en.fal, keep)).toBe(en.fal);
  });
});
