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
    await S.deletePreset("speedy", "Speedy");
    flush();
    expect(methods[0]).toBe(S.METHOD.presetDelete);
    expect(methods).toEqual(expect.arrayContaining([S.METHOD.routing, S.METHOD.models, S.METHOD.aliases]));
    expect(S.defaults()?.model.ref).toBe("polymind/free");
  });
});

describe("what a delete changed besides", () => {
  async function remove(answer: Record<string, unknown>, act: (S: typeof import("./store.ts")) => Promise<void>) {
    const S = await import("./store.ts");
    const methods: string[] = [];
    S.bindApp({
      gateway: {
        snapshot: {
          client: {
            request: (method: string) => {
              methods.push(method);
              const lists = { prefs: { only: [] }, presets: [], providers: [], aliases: [], models: [], defaults: { model: { ref: "polymind/auto" }, planModel: null } };
              return Promise.resolve(/delete/i.test(method) ? answer : lists);
            },
          },
        },
        subscribeEvents: () => () => undefined,
        subscribe: () => () => undefined,
      },
    } as unknown as import("../../app/context-types.ts").ApplicationContext);
    S.setNotice(null);
    flush();
    await act(S);
    flush();
    return { text: S.notice()?.text ?? null, methods, S };
  }

  it("is told after a custom provider is deleted, in the UI language", async () => {
    const answer = { deleted: true, defaultsReset: ["model", "planModel"], routingCleaned: ["only"], fallbacksCleaned: [], aliasesChanged: ["fast"], aliasesRemoved: ["lab"], presetsChanged: [], presetsWithoutModel: ["mine"] };
    locale.value = "en";
    const en = await remove(answer, (S) => S.deleteCustom("lab", "My {name} $& lab"));
    expect(en.text).toBe(
      "“My {name} $& lab” was deleted. The default model is Auto (free first) again. Plan mode uses the default model again. " +
        "It was taken out of the provider lists on the Routing tab. The “only these providers” list is empty now, so every provider can be used. " +
        "These aliases go on with their other models: @fast. These aliases had no other model and were removed: @lab. " +
        "These presets have no usable model now; edit them: mine.",
    );
    // the routing lists on the other tab are read again too
    expect(en.methods).toEqual(expect.arrayContaining([en.S.METHOD.models, en.S.METHOD.aliases, en.S.METHOD.routing]));
    locale.value = "tr";
    const tr = await remove(answer, (S) => S.deleteCustom("lab", "Lab"));
    expect(tr.text).toMatch(/^“Lab” silindi\. Varsayılan model yeniden Otomatik/);
    expect(tr.text).toContain("kaldırıldılar: @lab.");
    locale.value = "en";
  });

  it("is told after a preset is deleted", async () => {
    const done = await remove({ deleted: true, defaultsReset: ["planModel"] }, (S) => S.deletePreset("speedy", "Speedy"));
    expect(done.text).toBe("“Speedy” was deleted. Plan mode uses the default model again.");
  });

  const using = { automationsUsing: ["Nightly"], channelsUsing: ["Team"], templatesUsing: ["Report"], agentsUsing: ["Writer", "Coder"] };

  it("names what still uses the models of a deleted provider, the council too", async () => {
    const answer = { deleted: true, defaultsReset: [], ...using, councilProjectsUsing: ["Default council roles", "Site"], councilPinsUsing: ["Codex"] };
    const en = await remove(answer, (S) => S.deleteCustom("lab", "Lab"));
    expect(en.text).toBe(
      "“Lab” was deleted. These automations still use its models; pick another model for them: Nightly. " +
        "These channels still use its models; pick another model for them: Team. " +
        "These templates still use its models; pick another model for them: Report. " +
        "These agents still use its models; pick another model for them: Writer, Coder. " +
        "Council roles still use its models; pick another model for the roles of: Default council roles, Site. " +
        "These council agents are pinned to one of its models; check their model: Codex.",
    );
    locale.value = "tr";
    const tr = await remove(answer, (S) => S.deleteCustom("lab", "Lab"));
    locale.value = "en";
    expect(tr.text).toBe(
      "“Lab” silindi. Bu otomasyonlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: Nightly. " +
        "Bu kanallar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: Team. " +
        "Bu şablonlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: Report. " +
        "Bu ajanlar hâlâ onun modellerini kullanıyor; onlar için başka bir model seçin: Writer, Coder. " +
        "Konsey rolleri hâlâ onun modellerini kullanıyor; şunların rolleri için başka bir model seçin: Default council roles, Site. " +
        "Bu konsey ajanları onun modellerinden birine sabitlenmiş; modellerini kontrol edin: Codex.",
    );
  });

  it("speaks of the preset, not of its models, after a preset is deleted", async () => {
    const answer = { deleted: true, defaultsReset: [], ...using };
    const en = await remove(answer, (S) => S.deletePreset("speedy", "Speedy"));
    expect(en.text).toBe(
      "“Speedy” was deleted. These automations still use this preset; pick a model for them: Nightly. " +
        "These channels still use this preset; pick a model for them: Team. " +
        "These templates still use this preset; pick a model for them: Report. " +
        "These agents still use this preset; pick a model for them: Writer, Coder.",
    );
    locale.value = "tr";
    const tr = await remove(answer, (S) => S.deletePreset("speedy", "Speedy"));
    locale.value = "en";
    expect(tr.text).toBe(
      "“Speedy” silindi. Bu otomasyonlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: Nightly. " +
        "Bu kanallar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: Team. " +
        "Bu şablonlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: Report. " +
        "Bu ajanlar hâlâ bu ön ayarı kullanıyor; onlar için bir model seçin: Writer, Coder.",
    );
  });

  it("is not told when nothing else changed", async () => {
    expect((await remove({ deleted: true, defaultsReset: [] }, (S) => S.deleteCustom("lab", "Lab"))).text).toBeNull();
    // an older server
    expect((await remove({ deleted: true }, (S) => S.deleteCustom("lab", "Lab"))).text).toBeNull();
  });
});
