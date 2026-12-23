// Phone install banner can be dismissed (re6-phone-ui #19, proposed S2-187): "Not now" hides it and the choice is kept
// in the KeyStore settings, so the next start does not show it again.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { INSTALL_DISMISSED_SETTING, dismissInstallHint, installHintDismissed } from "../pages/remote/install.ts";
import { DICTIONARIES } from "./i18n.ts";
import { KeyStore, MemoryKV } from "./key-store.ts";

describe("install hint Not now", () => {
  it("is not dismissed on a fresh phone, and stays dismissed after Not now for a new KeyStore on the same storage", async () => {
    const kv = new MemoryKV();
    const keys = new KeyStore(kv);
    expect(await installHintDismissed(keys)).toBe(false);
    await dismissInstallHint(keys);
    expect(await keys.getSetting(INSTALL_DISMISSED_SETTING)).toBe(true);
    // a reload builds a new store over the same storage
    expect(await installHintDismissed(new KeyStore(kv))).toBe(true);
  });

  it("a store that cannot be read shows the hint, one that cannot be written does not throw", async () => {
    const broken = {
      getSetting: async () => {
        throw new Error("blocked");
      },
      setSetting: async () => {
        throw new Error("blocked");
      },
    } as unknown as KeyStore;
    expect(await installHintDismissed(broken)).toBe(false);
    await expect(dismissInstallHint(broken)).resolves.toBeUndefined();
  });

  it("both banners carry the Not now button, and the page passes the phone's store", () => {
    const src = readFileSync(new URL("../pages/remote/install.ts", import.meta.url), "utf8");
    expect(src.match(/notNow\(\)/g)?.length).toBe(2);
    expect(src).toMatch(/if \(dismissed !== false\) return;/);
    const computers = readFileSync(new URL("../pages/remote/computers.ts", import.meta.url), "utf8");
    expect(computers).toMatch(/installHint\(app\.keys\)/);
    // Settings always offers it, so a dismissed hint can still be found
    const account = readFileSync(new URL("../pages/remote/account.ts", import.meta.url), "utf8");
    expect(account).toMatch(/installHint\(app\.keys, \{ dismissible: false \}\)/);
    expect(DICTIONARIES.en["install.notNow"]).toBe("Not now");
    expect(DICTIONARIES.tr["install.notNow"]).toBe("Şimdi değil");
  });
});
