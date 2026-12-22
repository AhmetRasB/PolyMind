// S2-19 (Meetings): a dropped connection keeps the page mounted and says "Reconnecting" instead of unmounting it.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const src = readFileSync(new URL("./meetings-page.tsx", import.meta.url), "utf8");
const strings = readFileSync(new URL("./i18n.ts", import.meta.url), "utf8");

describe("Meetings page on a dropped connection", () => {
  it("keeps the panels mounted once they were shown", () => {
    expect(src).toMatch(/<Show when=\{mounted\(\)\}>\s*<ErrorNote/);
    expect(src).not.toMatch(/<Show\s+when=\{gw\.connected\(\)\}\s+fallback=/);
    expect(src).toMatch(/mounted\(\) \? pm\("common\.reconnecting"\) : pm\("common\.disconnected"\)/);
  });

  it("has the Reconnecting text in English and Turkish", () => {
    expect(strings.match(/"common\.reconnecting":/g)?.length).toBe(2);
  });
});
