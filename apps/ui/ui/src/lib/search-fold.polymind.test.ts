// S2-15: Turkish-aware case folding for UI search.
import { describe, expect, it } from "vitest";
import { foldSearchText, searchTextIncludes } from "./search-fold.ts";

describe("foldSearchText", () => {
  it("matches Turkish capitals both ways", () => {
    expect(searchTextIncludes("İstanbul notları", "istanbul")).toBe(true);
    expect(searchTextIncludes("inceler", "İNCELER")).toBe(true);
    expect(searchTextIncludes("INCELER", "inceler")).toBe(true);
    expect(searchTextIncludes("Kırmızı", "KIRMIZI")).toBe(true);
  });

  it("keeps other letters and English text working", () => {
    expect(searchTextIncludes("Council", "COUN")).toBe(true);
    expect(searchTextIncludes("Çiçek", "çiç")).toBe(true);
    expect(searchTextIncludes("Usage", "council")).toBe(false);
    expect(foldSearchText("  Şehir  ")).toBe("şehir");
    expect(foldSearchText(undefined)).toBe("");
  });
});
