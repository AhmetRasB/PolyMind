import { describe, expect, it } from "vitest";
import { controlUiAccentFocus } from "../../app/accent-contrast.ts";
import { focusWhenInteractive } from "./focus-restore.ts";
import { skipToTarget } from "./skip-link.ts";

function lum(hex: string): number {
  const c = (o: number) => {
    const v = Number.parseInt(hex.slice(o, o + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * c(1) + 0.7152 * c(3) + 0.0722 * c(5);
}
const ratio = (a: string, b: string) => (Math.max(lum(a), lum(b)) + 0.05) / (Math.min(lum(a), lum(b)) + 0.05);

describe("skip to main content", () => {
  it("focuses the target and keeps the URL", () => {
    let prevented = false;
    const doc = { activeElement: null as unknown };
    const attrs = new Map<string, string>();
    const target = {
      ownerDocument: doc,
      hasAttribute: (n: string) => attrs.has(n),
      setAttribute: (n: string, v: string) => attrs.set(n, v),
      focus: () => {
        doc.activeElement = target;
      },
    };
    const moved = skipToTarget({ preventDefault: () => (prevented = true) }, target as unknown as HTMLElement);
    expect(prevented).toBe(true);
    expect(moved).toBe(true);
    expect(attrs.get("tabindex")).toBe("-1");
  });

  it("leaves the link alone without a target", () => {
    let prevented = false;
    expect(skipToTarget({ preventDefault: () => (prevented = true) }, null)).toBe(false);
    expect(prevented).toBe(false);
  });
});

describe("focus after the drawer closes", () => {
  it("waits until the trigger is no longer inside an inert subtree", () => {
    const queue: Array<() => void> = [];
    let inert = true;
    const focused: unknown[] = [];
    const trigger = { closest: () => (inert ? {} : null) } as unknown as HTMLElement;
    focusWhenInteractive(() => trigger, (el) => focused.push(el), (fn) => queue.push(fn));
    queue.shift()?.();
    expect(focused).toEqual([]);
    inert = false;
    queue.shift()?.();
    expect(focused).toEqual([trigger]);
  });

  it("gives up waiting after a few frames", () => {
    const queue: Array<() => void> = [];
    const focused: unknown[] = [];
    const trigger = { closest: () => ({}) } as unknown as HTMLElement;
    focusWhenInteractive(() => trigger, (el) => focused.push(el), (fn) => queue.push(fn), 2);
    while (queue.length) queue.shift()?.();
    expect(focused).toEqual([trigger]);
  });
});

describe("focus ring colour", () => {
  it("stays visible (3:1) on a dark page with a bright accent", () => {
    const page = ["#0e1015", "#1f2330", "#191c24"];
    const accentStates = ["#14b8a6", "#3cc6b7", "#12a292", "#000000", "#ffffff"];
    const ring = controlUiAccentFocus("#14b8a6", accentStates, page);
    for (const p of page) {
      expect(ratio(ring, p)).toBeGreaterThanOrEqual(3);
    }
  });

  it("keeps a dark ring on a light page", () => {
    const ring = controlUiAccentFocus("#14b8a6", ["#14b8a6"], ["#faf9f7", "#ffffff"]);
    expect(ratio(ring, "#faf9f7")).toBeGreaterThanOrEqual(3);
    expect(lum(ring)).toBeLessThan(0.2);
  });
});
