// S2-18 (phone part): renaming this phone uses the shared name rule (lib/name-rule.ts): Unicode letters pass, length
// counts characters, bidi and invisible characters are refused with their own message before the relay is asked.
import { describe, expect, it } from "vitest";
import { App, DEFAULT_CONFIG } from "./app.ts";
import { DICTIONARIES } from "./i18n.ts";
import { MemoryKV } from "./key-store.ts";
import { RelayError } from "./relay-client.ts";

const codeOf = (p: Promise<unknown>) => p.then(() => "ok", (e: unknown) => (e instanceof RelayError ? e.code : String(e)));

describe("phone name rule (S2-18)", () => {
  it("accepts Turkish letters and counts characters, not UTF-16 units", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    expect(await app.renameThisPhone("  kişisel telefon  ")).toBe("kişisel telefon");
    expect(await app.keys.getSetting(`phoneName:${app.origin}`)).toBe("kişisel telefon");
    // 64 emoji are 128 UTF-16 units but 64 characters
    expect(await codeOf(app.renameThisPhone("📱".repeat(64)))).toBe("ok");
    expect(await codeOf(app.renameThisPhone("📱".repeat(65)))).toBe("BAD_NAME");
    expect(await codeOf(app.renameThisPhone("   "))).toBe("BAD_NAME");
  });

  it("refuses bidi, zero-width and control characters without asking the relay", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    let asked = 0;
    (app.client as unknown as { renameDevice: () => Promise<void> }).renameDevice = async () => {
      asked++;
    };
    for (const bad of ["\u202Eenohp", "pho\u200Bne", "a\u2066b", "line\nbreak", "ph\uFEFFone"]) {
      expect(await codeOf(app.renameThisPhone(bad))).toBe("BAD_NAME_CHARS");
    }
    expect(asked).toBe(0);
    expect(await app.keys.getSetting(`phoneName:${app.origin}`)).toBeUndefined();
    expect(DICTIONARIES.en["err.BAD_NAME_CHARS"]).toBeTruthy();
    expect(DICTIONARIES.tr["err.BAD_NAME_CHARS"]).toBeTruthy();
  });
});
