import { describe, expect, it } from "vitest";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";
import { DICTIONARIES, countdown, detectLang, tr } from "./i18n.ts";

function sources(dir: string, out: string[] = []): string[] {
  for (const e of readdirSync(dir)) {
    const p = join(dir, e);
    if (statSync(p).isDirectory()) {
      if (e !== "wasm") sources(p, out);
    } else if (/\.ts$/.test(e) && !/\.test\.ts$/.test(e) && e !== "i18n.ts") out.push(p);
  }
  return out;
}

describe("remote i18n", () => {
  const root = new URL("../", import.meta.url).pathname;
  it("English and Turkish have exactly the same keys and no empty strings", () => {
    expect(Object.keys(DICTIONARIES.tr).sort()).toEqual(Object.keys(DICTIONARIES.en).sort());
    for (const l of ["en", "tr"] as const) for (const [k, v] of Object.entries(DICTIONARIES[l])) expect(v.trim(), `${l}:${k}`).not.toBe("");
  });
  it("placeholders match between languages", () => {
    for (const [k, v] of Object.entries(DICTIONARIES.en)) {
      const a = [...v.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
      const b = [...DICTIONARIES.tr[k]!.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
      expect(b, k).toEqual(a);
    }
  });
  it("every literal key used in the sources exists", () => {
    const files = [...sources(join(root, "remote")), ...sources(join(root, "pages/remote"))];
    const used = new Set<string>();
    for (const f of files) for (const m of readFileSync(f, "utf8").matchAll(/\btr\(\s*["']([a-zA-Z0-9_.-]+)["']/g)) used.add(m[1]!);
    expect(used.size).toBeGreaterThan(80);
    for (const k of used) expect(DICTIONARIES.en[k], k).toBeDefined();
  });
  it("every relay error code and close kind has a message", () => {
    for (const c of ["UNAUTHORIZED", "TOKEN_EXPIRED", "SESSION_REVOKED", "TERMS_REQUIRED", "AUTH_DENIED", "ACCOUNT_SUSPENDED", "DEVICE_REVOKED", "OFFER_INVALID", "LIMIT_REACHED", "AUTH_EXPIRED", "RATE_LIMITED", "UPSTREAM_ERROR", "MAIL_UNAVAILABLE", "GITHUB_UNAVAILABLE", "CODE_INVALID", "BAD_REQUEST", "INTERNAL"]) expect(tr(`err.${c}`, {}, null), c).not.toBeNull();
    for (const k of ["normal", "local", "revoked", "unauthorized", "terms", "account-deleted", "offline", "rate-limited", "overloaded", "replaced", "timeout", "protocol", "going-away", "network"]) expect(tr(`close.${k}`, {}, null), k).not.toBeNull();
  });
  it("approval countdown shows hours, never 359 minutes", () => {
    expect(countdown(6 * 3600 - 29)).toBe("5:59:31");
    expect(countdown(125)).toBe("2:05");
    expect(countdown(9)).toBe("9 s");
  });
  it("Turkish uses the formal form, like the desktop", () => {
    for (const [k, v] of Object.entries(DICTIONARIES.tr)) expect(v, k).not.toMatch(/\b(senin|sana|seni|yapabilirsin|girebilirsin|açabilirsin)\b/i);
  });
  it("detects Turkish from the browser language unless the user chose", () => {
    expect(detectLang({ language: "tr-TR" })).toBe("tr");
    expect(detectLang({ language: "en-US" })).toBe("en");
    expect(detectLang({ language: "tr-TR" }, "en")).toBe("en");
  });
});
