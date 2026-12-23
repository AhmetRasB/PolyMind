import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value, t: (k: string) => k }));

import { ps } from "../studio/i18n.ts";
import { reviewButton, savedSwitchedOff, transportBadge } from "./logic.ts";

afterEach(() => {
  locale.value = "en";
});

describe("the review of a plugin's tool servers", () => {
  const on = { name: "on", transport: "stdio", runsProgram: true, enabled: true, exists: false, problem: null };
  const off = { ...on, name: "off", enabled: false };
  const http = { ...on, name: "http", transport: "http", runsProgram: false };
  const button = (...names: string[]) => {
    const text = reviewButton([on, off, http], new Set(names));
    return ps(text.key, text.params);
  };

  it("counts only servers that start a program as running", () => {
    expect(button("off")).toBe("Import 1");
    expect(button("http")).toBe("Import 1");
    expect(button("on")).toBe("Run and import 1");
    expect(button("on", "off", "http")).toBe("Import 3, run 1");
    locale.value = "tr";
    expect(button("off")).toBe("1 sunucuyu aktar");
    expect(button("on", "off")).toBe("2 sunucuyu aktar, 1 tanesini çalıştır");
  });

  it("marks a server that is saved switched off, but not one that cannot be imported", () => {
    expect([on, off, http].map(savedSwitchedOff)).toEqual([false, true, false]);
    expect(savedSwitchedOff({ ...off, exists: true })).toBe(false);
    expect(savedSwitchedOff({ ...off, problem: "needs either `command` or `url`" })).toBe(false);
  });

  it("has no type badge for an entry without a command or address", () => {
    expect(transportBadge({ transport: "" })).toBeNull();
    expect(transportBadge(http)).toBe("http");
  });

  it("is what the page shows", () => {
    const page = readFileSync(new URL("./packs-page.tsx", import.meta.url), "utf8");
    expect(page).toContain("{ps(button().key, button().params)}");
    expect(page).toMatch(/<Show when=\{savedSwitchedOff\(s\(\)\)\}>\s*<span class="pm-skills-hint pm-skills-block">\{ps\("mcp\.importOff"\)\}/u);
    expect(page).toContain("<Show when={transportBadge(s())}>");
    expect(page).not.toContain("{s().transport}</span>");
  });
});
