// qa9: controls that write config keys the server refuses are not offered.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  configSelectionFromSearch,
  configSectionKeysForPage,
} from "../../pages/config/config-sections.ts";
import { SETTINGS_SEARCH_TARGETS } from "../../pages/config/settings-targets.ts";
import { serverKeepsConfigPath } from "./server-config-keys.ts";

const source = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

describe("serverKeepsConfigPath", () => {
  it("knows the keys the server stores", () => {
    for (const path of [
      ["ui", "prefs", "locale"],
      ["agents", "defaults", "model", "primary"],
      ["agents", "defaults", "planModel"],
      ["mcp", "servers", "files", "enabled"],
      ["polymind", "routing", "freeOnly"],
    ]) {
      expect(serverKeepsConfigPath(path), path.join(".")).toBe(true);
    }
  });

  it("knows the keys the server refuses or drops", () => {
    for (const path of [
      [],
      ["tools", "profile"],
      ["browser", "enabled"],
      ["gateway", "controlUi", "sessionObserver"],
      ["plugins", "slots", "memory"],
      ["models", "providers", "x"],
      ["agents", "entries", "main", "skills"],
      ["agents", "defaults", "utilityModel"],
      ["mcp", "apps", "enabled"],
    ]) {
      expect(serverKeepsConfigPath(path), path.join(".")).toBe(false);
    }
  });

  it("names the same top-level sections as the server", () => {
    // The document the server builds has one object per section.
    const rust = source("../../../../../../crates/pm-ui-server/src/methods/config.rs");
    for (const section of ["ui", "agents", "mcp", "polymind"]) {
      expect(rust, section).toContain(`        "${section}": {`);
      expect(serverKeepsConfigPath([section]), section).toBe(true);
    }
    expect(serverKeepsConfigPath(["tools"])).toBe(false);
  });
});

describe("settings that cannot be saved", () => {
  it("have no section on the agent defaults page", () => {
    expect(configSectionKeysForPage("ai-agents")).toEqual(["agents"]);
    for (const section of ["tools", "session", "skills"]) {
      expect(configSelectionFromSearch("ai-agents", `?section=${section}`).activeSection).toBe("agents");
    }
  });

  it("are not found by the settings search", () => {
    const text = JSON.stringify(SETTINGS_SEARCH_TARGETS);
    for (const key of ["toolWorkflows", "sessionStorage", "sessionObserver", "toolProfile", "browserEnabled"]) {
      expect(text, key).not.toContain(key);
    }
  });
});
