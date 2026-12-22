import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("./reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
vi.mock("../i18n/index.ts", () => ({
  i18n: { getLocale: () => locale.value },
  t: (key: string) => key,
}));

import { resolveSessionDisplayName } from "./session-display.ts";

describe("session names in the UI language", () => {
  it("names the main session in English and Turkish", () => {
    locale.value = "en";
    expect(resolveSessionDisplayName("agent:main:main")).toBe("Main session");
    locale.value = "tr";
    expect(resolveSessionDisplayName("agent:main:main")).toBe("Ana oturum");
    expect(resolveSessionDisplayName("main")).toBe("Ana oturum");
  });

  it("replaces the server's seeded English title but keeps a user's own title", () => {
    locale.value = "tr";
    expect(resolveSessionDisplayName("agent:main:main", { label: "Main" })).toBe("Ana oturum");
    expect(resolveSessionDisplayName("agent:main:main", { displayName: "main" })).toBe("Ana oturum");
    expect(resolveSessionDisplayName("agent:main:main", { label: "Mainframe notes" })).toBe("Mainframe notes");
    expect(resolveSessionDisplayName("agent:main:other", { label: "Main" })).toBe("Main");
    locale.value = "en";
  });

  it("localizes channel group names", () => {
    locale.value = "tr";
    expect(resolveSessionDisplayName("agent:main:telegram:group:123")).toBe("Telegram grubu");
    locale.value = "en";
    expect(resolveSessionDisplayName("agent:main:telegram:group:123")).toBe("Telegram group");
  });
});
