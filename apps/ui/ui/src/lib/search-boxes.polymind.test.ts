// Search boxes and slash commands on the OpenClaw screens fold Turkish letters (S2-15). They used toLowerCase or
// toLocaleLowerCase, which on a Turkish system even stops "igloo" from finding "Igloo".
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import {
  buildFallbackSlashCommands,
  buildSlashCommandsFromEntries,
  getSlashCommandCompletions,
  parseSlashCommand,
  replaceSlashCommands,
  unknownSlashCommandName,
} from "./chat/commands.ts";

let filterLoginProviders: typeof import("../pages/model-providers/login-providers.ts").filterLoginProviders;
beforeAll(async () => {
  // The module imports views that define custom elements; the tests run without a DOM.
  vi.stubGlobal("HTMLElement", class {});
  vi.stubGlobal("customElements", { define() {}, get() {} });
  ({ filterLoginProviders } = await import("../pages/model-providers/login-providers.ts"));
});
afterAll(() => vi.unstubAllGlobals());

const src = join(dirname(fileURLToPath(import.meta.url)), "..");

describe("Turkish letters in search boxes", () => {
  it("finds a provider by its name in Turkish capitals", () => {
    const group = (id: string, label: string) =>
      ({ id, label, authProviders: [], apiKeyProviders: [], choices: [] }) as never;
    const groups = [group("gemini", "Gemini"), group("groq", "Groq"), group("mine", "Işık")];
    expect(filterLoginProviders(groups, "GEMİNİ").map((g) => g.id)).toEqual(["gemini"]);
    expect(filterLoginProviders(groups, "ışık").map((g) => g.id)).toEqual(["mine"]);
    expect(filterLoginProviders(groups, "IŞIK").map((g) => g.id)).toEqual(["mine"]);
  });

  it("reads a slash command typed in Turkish capitals", () => {
    replaceSlashCommands(
      buildSlashCommandsFromEntries([
        { name: "init", textAliases: ["/init"], description: "Init", source: "native" },
      ] as unknown as Parameters<typeof buildSlashCommandsFromEntries>[0]),
    );
    try {
      expect(parseSlashCommand("/İNİT now")?.command.name).toBe("init");
      expect(parseSlashCommand("/INIT")?.command.name).toBe("init");
      expect(unknownSlashCommandName("/İNİT")).toBeNull();
      expect(getSlashCommandCompletions("İNİ")[0]?.name).toBe("init");
    } finally {
      replaceSlashCommands(buildFallbackSlashCommands());
    }
  });

  it("no search box in components or pages folds with the system locale alone", () => {
    const files = ["components", "pages"].flatMap((dir) =>
      readdirSync(join(src, dir), { recursive: true, encoding: "utf8" })
        .map((file) => join(dir, file))
        .filter((file) => /\.tsx?$/u.test(file) && !/test|pages[\\/](?:chat|remote)[\\/]/u.test(file)),
    );
    expect(files.length).toBeGreaterThan(100);
    const offenders = files.filter((file) => {
      const text = readFileSync(join(src, file), "utf8");
      return text.includes("toLocaleLowerCase()") && !text.includes("foldSearchCase");
    });
    expect(offenders).toEqual([]);
  });
});
