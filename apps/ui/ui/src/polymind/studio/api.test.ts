import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value, t: (k: string) => k }));

import { errorMessage } from "./api.ts";

const coded = (code: string, message: string, extra: Record<string, unknown> = {}) =>
  Object.assign(new Error(message), { details: { code, ...extra } });

describe("studio file and model codes (S2-172)", () => {
  it("words FILE_NOT_ALLOWED and FILE_TYPE_NOT_OPENABLE in the UI language, not the server's guess", () => {
    locale.value = "tr";
    expect(errorMessage(coded("FILE_NOT_ALLOWED", "this file cannot be used: only files in your own folders"))).toMatch(/^Bu dosya kullanılamaz/);
    expect(errorMessage(coded("FILE_TYPE_NOT_OPENABLE", "only documents, images"))).toMatch(/Klasörde göster/);
    locale.value = "en";
    expect(errorMessage(coded("FILE_NOT_ALLOWED", "Bu dosya kullanılamaz"))).toMatch(/^This file cannot be used/);
    expect(errorMessage(coded("FILE_TYPE_NOT_OPENABLE", "Buradan yalnızca"))).toMatch(/Show in folder/);
  });

  it("names the refs of unknown_model", () => {
    locale.value = "en";
    expect(errorMessage(coded("unknown_model", "model: unknown model a/b", { refs: ["a/b"] }))).toContain("a/b");
  });

  it("says known library texts in Turkish", () => {
    locale.value = "tr";
    expect(errorMessage(new Error("unknown collection: x"))).toBe("Böyle bir koleksiyon yok: x");
    expect(errorMessage(new Error("this collection is already being indexed"))).toMatch(/zaten dizine/);
    locale.value = "en";
  });

  it("keeps other messages", () => {
    expect(errorMessage(new Error("disk full"))).toBe("disk full");
    expect(errorMessage({ message: "x" })).toBe("x");
  });
});
