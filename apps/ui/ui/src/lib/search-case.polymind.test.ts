// S2-15: the shared search folding (apps/ui/src/shared/search-case.ts) matches Turkish capitals, and the session,
// message and settings search that build on it do too.
import { describe, expect, it } from "vitest";
import { foldSearchCase } from "../../../src/shared/search-case.ts";
import { normalizeSessionSearchText } from "../../../src/shared/session-search-text.ts";
import { createSettingsSearchTextMatcher } from "./settings-navigation.ts";
import { matchFoldedQuery } from "./text-match.ts";

const includes = (text: string, query: string) => foldSearchCase(text).includes(foldSearchCase(query));

describe("foldSearchCase (S2-15)", () => {
  it('finds "İstanbul" from "istanbul" and "inceler" from "İNCELER"', () => {
    expect(includes("İstanbul gezisi", "istanbul")).toBe(true);
    expect(includes("dosyaları inceler", "İNCELER")).toBe(true);
    expect(includes("INCELER", "inceler")).toBe(true);
    expect(includes("Kırmızı", "KIRMIZI")).toBe(true);
    expect(includes("Council", "COUN")).toBe(true);
    expect(includes("Usage", "council")).toBe(false);
  });

  it("still matches text a caller already lowercased with the default locale", () => {
    // Plain toLowerCase leaves "i" plus a combining dot for "İ".
    expect(includes("İstanbul".toLowerCase(), "ISTANBUL")).toBe(true);
    expect(foldSearchCase("ΟΔΟΣ")).toBe("οδοσ");
  });

  it("is used by session and message search", () => {
    expect(normalizeSessionSearchText("İstanbul: plan")).toContain("istanbul");
    expect(normalizeSessionSearchText("İNCELER")).toBe(normalizeSessionSearchText("inceler"));
    const hit = matchFoldedQuery("Notlar: İstanbul", "istanbul");
    expect(hit).toEqual({ start: 8, end: 16 });
  });

  it("is used by the settings search", () => {
    expect(createSettingsSearchTextMatcher("istanbul")("İstanbul sunucusu")).toBe(true);
    expect(createSettingsSearchTextMatcher("İNCELER")("inceler")).toBe(true);
  });
});
