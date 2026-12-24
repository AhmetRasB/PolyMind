import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value, t: (k: string) => k }));

import { ps } from "../studio/i18n.ts";
import { reviewButton, savedSwitchedOff, serversLeftText, transportBadge } from "./logic.ts";
import { tl } from "./strings.ts";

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

describe("the intro of the review (S2-286)", () => {
  it("does not say that every ticked server runs", () => {
    expect(tl("mcpIntro")).not.toContain("each will run");
    expect(tl("mcpIntro")).toContain("saved switched off starts only when you switch it on");
    locale.value = "tr";
    expect(tl("mcpIntro")).toContain("ancak siz açınca başlar");
  });
});

describe("the servers that stay when a plugin is removed (S2-285)", () => {
  it("tells one that could not be removed from one that was not to be removed", () => {
    expect(serversLeftText([], true)).toBeNull();
    expect(serversLeftText(["a"], false)).toBe("serversLeft");
    expect(serversLeftText(["a"], true)).toBe("serversNotRemoved");
    expect(tl("serversNotRemoved", { list: "a" })).toContain("could not be removed. They stay and can still run: a.");
    locale.value = "tr";
    expect(tl("serversNotRemoved", { list: "a" })).toContain("kaldırılamadı");
    const page = readFileSync(new URL("./packs-page.tsx", import.meta.url), "utf8");
    expect(page).toContain("const stay = serversLeftText(left, removeServers);");
  });
});
