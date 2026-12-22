// S2-159: the calendar rename field gets focus once it is in the page (one microtask was not always enough), so Esc
// right after opening reaches its own handler and cancels only the rename.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { focusWhenConnected } from "../access/logic.ts";

const src = readFileSync(new URL("./calendar-sources.tsx", import.meta.url), "utf8");

describe("calendar rename field", () => {
  it("is focused with focusWhenConnected, not a single microtask", () => {
    expect(src).toMatch(/ref=\{\(el\) => focusWhenConnected\(el\)\}/);
    expect(src).not.toMatch(/queueMicrotask\(\(\) => el\.focus\(\)\)/);
  });

  it("Esc cancels the rename without closing the dialog", () => {
    const i = src.indexOf('e.key === "Escape"');
    expect(i).toBeGreaterThan(0);
    const handler = src.slice(i, i + 300);
    expect(handler).toMatch(/preventDefault\(\)/);
    expect(handler).toMatch(/stopPropagation\(\)/);
    expect(handler).toMatch(/setEditing\(null\)/);
  });

  it("an element inserted a few frames later still gets focus", async () => {
    let connected = false;
    let focused = 0;
    const frames: Array<() => void> = [];
    focusWhenConnected({ get isConnected() { return connected; }, focus: () => void focused++ }, 10, (cb) => frames.push(cb));
    await Promise.resolve();
    expect(focused).toBe(0);
    frames.shift()!();
    connected = true;
    frames.shift()!();
    expect(focused).toBe(1);
  });
});
