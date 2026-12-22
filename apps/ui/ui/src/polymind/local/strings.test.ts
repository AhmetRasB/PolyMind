import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));

import { localErrorOf } from "./strings.ts";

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
