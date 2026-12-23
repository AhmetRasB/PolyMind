import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));

import { catalogText, localErrorOf } from "./strings.ts";
import { readFileSync } from "node:fs";

const coded = (code: string, message: string) => Object.assign(new Error(message), { details: { code } });

describe("local page error codes (S2-171)", () => {
  it("words provider_exists and the key codes in English and Turkish", () => {
    locale.value = "tr";
    expect(localErrorOf(coded("provider_exists", "a provider with the id 'lab' already exists"))).toMatch(/sağlayıcı zaten var/);
    expect(localErrorOf(coded("key_exists", "a key named 'x' already exists"))).toMatch(/zaten var/);
    expect(localErrorOf(coded("key_invisible_chars", "that key contains invisible characters"))).toMatch(/görünmeyen/);
    expect(localErrorOf(coded("key_too_long", "too long"))).toContain("4096");
    locale.value = "en";
    expect(localErrorOf(coded("provider_exists", "x"))).toMatch(/already exists/);
    expect(localErrorOf(coded("key_invisible_chars", "x"))).toMatch(/invisible characters/);
  });

  it("still maps the known English texts without a code", () => {
    locale.value = "tr";
    expect(localErrorOf(new Error("'openai' is a built-in provider id"))).toMatch(/yerleşik/);
  });
});

describe("local catalog notes in Turkish (S2-130)", () => {
  it("reads noteTr / licenseTr from the server, English otherwise", () => {
    locale.value = "tr";
    expect(catalogText("multilingual (good for Turkish), long inputs", "çok dilli (Türkçe için iyi), uzun girdiler")).toBe("çok dilli (Türkçe için iyi), uzun girdiler");
    expect(catalogText("see model page", "")).toBe("see model page");
    expect(catalogText("MIT", undefined)).toBe("MIT");
    locale.value = "en";
    expect(catalogText("tiny, English", "çok küçük, İngilizce")).toBe("tiny, English");
  });
  it("has no English-keyed map any more and the page passes the Turkish fields", () => {
    const strings = readFileSync(new URL("./strings.ts", import.meta.url), "utf8");
    const page = readFileSync(new URL("./local-page.tsx", import.meta.url), "utf8");
    expect(strings).not.toContain("CATALOG_TR");
    expect(page).toContain("catalogText(props.m.note, props.m.noteTr)");
    expect(page).toContain("catalogText(props.m.license, props.m.licenseTr)");
  });
});
