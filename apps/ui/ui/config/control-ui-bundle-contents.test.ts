// S2-82: the shipped bundle carries no source maps and no `.build-inputs.json` list of source files.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { controlUiSourcemapEnabled } from "./control-ui-sourcemap.ts";

const viteConfigSource = readFileSync(join(dirname(fileURLToPath(import.meta.url)), "../vite.config.ts"), "utf8");

describe("bundle contents", () => {
  it("leaves source maps out unless asked for", () => {
    expect(controlUiSourcemapEnabled({})).toBe(false);
    expect(controlUiSourcemapEnabled({ OPENCLAW_CONTROL_UI_RELEASE_BUILD: "1" })).toBe(false);
    expect(controlUiSourcemapEnabled({ POLYMIND_UI_SOURCEMAP: "0" })).toBe(false);
    expect(controlUiSourcemapEnabled({ POLYMIND_UI_SOURCEMAP: "1" })).toBe(true);
    expect(viteConfigSource).toMatch(/sourcemap: controlUiSourcemapEnabled\(\)/u);
  });

  it("does not write the build-input list into the bundle", () => {
    expect(viteConfigSource).not.toMatch(/writeFileSync\([^)]*\.build-inputs\.json/u);
  });
});
