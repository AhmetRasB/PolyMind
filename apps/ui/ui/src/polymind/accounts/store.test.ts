import { flush } from "solid-js";
import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => (e instanceof Error ? e.message : String(e)) }));

import { errorText, keyAddParams, saveCustomParams } from "./store.ts";

const coded = (code: string, message: string) => Object.assign(new Error(message), { details: { code } });

describe("accounts add forms (S2-92, S2-171)", () => {
  it("send isNew so the server refuses a name or id that is already taken", () => {
    expect(keyAddParams("openai", "sk-abc", " work ")).toEqual({ provider: "openai", apiKey: "sk-abc", isNew: true, label: "work" });
    expect(keyAddParams("openai", "sk-abc", "")).toEqual({ provider: "openai", apiKey: "sk-abc", isNew: true });
    const custom = saveCustomParams({ id: "lab", displayName: "Lab", baseUrl: "http://x", apiKey: "", models: [] });
    expect(custom.isNew).toBe(true);
    expect(custom.apiKey).toBeUndefined();
  });

  it("words key_exists, provider_exists and the key codes in English and Turkish", () => {
    for (const lang of ["en", "tr"] as const) {
      locale.value = lang;
      for (const code of ["key_exists", "provider_exists", "key_invisible_chars", "key_too_long"]) {
        const text = errorText(coded(code, "a key named 'work' already exists"));
        expect(text).not.toContain("a key named");
        expect(text.length).toBeGreaterThan(10);
      }
    }
    locale.value = "tr";
    expect(errorText(coded("key_exists", "a key named 'work' already exists"))).toMatch(/zaten var/);
    expect(errorText(coded("provider_exists", "a provider with the id 'lab' already exists"))).toMatch(/zaten var/);
    locale.value = "en";
    expect(errorText(coded("key_too_long", "x"))).toContain("4096");
    // an error without a known code keeps its text
    expect(errorText(new Error("provider said no"))).toBe("provider said no");
  });
});

describe("provider switch (S2-95)", () => {
  it("moves back to the saved state when saving fails", async () => {
    const S = await import("./store.ts");
    const p = { id: "groq", enabled: true } as unknown as import("./store.ts").ProviderView;
    let fail = true;
    let rejectSave: (e: unknown) => void = () => undefined;
    const app = {
      gateway: {
        snapshot: {
          client: {
            request: (method: string) => {
              if (method === "polymind.providers.setEnabled" && fail) {
                return new Promise((_, reject) => (rejectSave = reject));
              }
              return Promise.resolve(method === "polymind.providers.list" ? { providers: [p] } : { ...p, enabled: false });
            },
          },
        },
        subscribeEvents: () => () => undefined,
        subscribe: () => () => undefined,
      },
    } as unknown as import("../../app/context-types.ts").ApplicationContext;
    S.bindApp(app);
    S.setProviders([p]);
    flush();
    const saving = S.setEnabled("groq", false);
    await Promise.resolve();
    flush();
    // the switch follows the click at once ...
    expect(S.providers()?.[0]?.enabled).toBe(false);
    rejectSave(new Error("disk full"));
    await saving;
    flush();
    // ... and moves back when the save fails, so its value changes and the checkbox is redrawn
    expect(S.providers()?.[0]?.enabled).toBe(true);
    expect(S.notice()?.tone).toBe("danger");
    fail = false;
    await S.setEnabled("groq", false);
    expect(S.providers()?.[0]?.enabled).toBe(false);
  });
});

describe("preset delete", () => {
  it("reads the defaults and aliases again: the server puts back what used the preset", async () => {
    const S = await import("./store.ts");
    const methods: string[] = [];
    const defaults = { model: { ref: "polymind/free" }, planModel: null };
    S.bindApp({
      gateway: {
        snapshot: {
          client: {
            request: (method: string) => {
              methods.push(method);
              return Promise.resolve({ prefs: {}, presets: [], aliases: [], models: [], defaults });
            },
          },
        },
        subscribeEvents: () => () => undefined,
        subscribe: () => () => undefined,
      },
    } as unknown as import("../../app/context-types.ts").ApplicationContext);
    await S.deletePreset("speedy");
    flush();
    expect(methods[0]).toBe(S.METHOD.presetDelete);
    expect(methods).toEqual(expect.arrayContaining([S.METHOD.routing, S.METHOD.models, S.METHOD.aliases]));
    expect(S.defaults()?.model.ref).toBe("polymind/free");
  });
});
