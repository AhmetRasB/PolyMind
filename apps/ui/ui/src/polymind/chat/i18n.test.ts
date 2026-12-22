import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { chatStringTables, ct, localizeSlashArgs } from "./i18n.ts";
import { friendlyRunError } from "./run-errors.ts";

const placeholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();

describe("chat strings", () => {
  it("has a Turkish text for every key, with the same placeholders", () => {
    const { en, tr } = chatStringTables;
    for (const key of Object.keys(en) as (keyof typeof en)[]) {
      expect(tr[key], key).toBeTruthy();
      expect(tr[key], key).not.toBe(en[key]);
      expect(placeholders(tr[key]), key).toEqual(placeholders(en[key]));
    }
  });

  it("follows the UI locale, including regional Turkish", () => {
    locale.value = "tr-TR";
    expect(ct("clear.confirm")).toBe("Temizle");
    locale.value = "en";
    expect(ct("clear.confirm")).toBe("Clear");
    locale.value = "de";
    expect(ct("clear.confirm")).toBe("Clear");
  });

  it("keeps unknown placeholders visible instead of printing undefined", () => {
    locale.value = "en";
    expect(ct("cmd.modeFailed", {})).toBe("Could not change the mode: {error}");
  });

  it("translates slash argument hints only in Turkish", () => {
    locale.value = "tr";
    expect(localizeSlashArgs("<model> [title] <unknown>")).toBe("<model> [başlık] <unknown>");
    locale.value = "en";
    expect(localizeSlashArgs("[title]")).toBe("[title]");
  });

  it("gives Turkish run errors", () => {
    locale.value = "tr";
    expect(friendlyRunError("Model error: rate limited: all 0 attempt(s) failed. Skipped 1 model(s) (no usable key (missing or disabled): 1)")).toContain(
      "anahtar",
    );
    locale.value = "en";
  });
});
