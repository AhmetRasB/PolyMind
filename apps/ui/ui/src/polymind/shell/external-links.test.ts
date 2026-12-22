import { describe, expect, it } from "vitest";
import { HostSupport, zoomAction } from "./external-links.ts";

function key(k: string, mods: { meta?: boolean; ctrl?: boolean; alt?: boolean } = { meta: true }): KeyboardEvent {
  return { key: k, metaKey: Boolean(mods.meta), ctrlKey: Boolean(mods.ctrl), altKey: Boolean(mods.alt) } as KeyboardEvent;
}

describe("zoomAction", () => {
  it("reads Cmd/Ctrl with + = - _ 0 by the typed character", () => {
    expect(zoomAction(key("="))).toBe("in");
    expect(zoomAction(key("+", { ctrl: true }))).toBe("in");
    expect(zoomAction(key("-"))).toBe("out");
    expect(zoomAction(key("_", { ctrl: true }))).toBe("out");
    expect(zoomAction(key("0"))).toBe("reset");
  });

  it("ignores plain keys, Alt combinations and other characters", () => {
    expect(zoomAction(key("=", {}))).toBeNull();
    expect(zoomAction(key("=", { meta: true, alt: true }))).toBeNull();
    expect(zoomAction(key("9"))).toBeNull();
  });
});

describe("HostSupport", () => {
  it("remembers an answer per connection and forgets it after a reconnect", () => {
    const s = new HostSupport();
    const a = {};
    const b = {};
    expect(s.get(a, "zoom")).toBeUndefined();
    s.set(a, "zoom", false);
    expect(s.get(a, "zoom")).toBe(false);
    expect(s.get(b, "zoom")).toBeUndefined();
    // a late answer from the old connection does not count for the new one
    s.set(a, "zoom", true);
    expect(s.get(b, "zoom")).toBeUndefined();
  });
});
