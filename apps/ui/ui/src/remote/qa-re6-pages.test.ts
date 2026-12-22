// QA pass re6 (phone pages): the fixes behind re6-phone-ui items 1, 2, 5, 11, 12, 14, 16, 21, 24 and the sign-out note,
// checked without a DOM (the pages are thin; the logic they use lives in app.ts and page-logic.ts).
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { App, DEFAULT_CONFIG } from "./app.ts";
import { MemoryKV } from "./key-store.ts";
import { DICTIONARIES } from "./i18n.ts";
import { GatewayRequestError } from "./gateway-lite.ts";
import { CONFIRMATION_TIMEOUT_MS } from "../polymind/access/remote-logic.ts";
import { LONG_MESSAGE_CHARS, cardDeadline, NOTICE_MAX, NOTICE_TTL_MS, PAIR_CANCEL_ARM_MS, accountLabel, clipCodePoints, foldedText, liveNotices, singleFlight } from "./page-logic.ts";
import type { ParsedLink } from "./pairing.ts";
import { RelayError } from "./relay-client.ts";
import { openErrorText } from "../pages/remote/chat.ts";

const pages = new URL("../pages/remote/", import.meta.url);
const read = (f: string) => readFileSync(new URL(f, pages), "utf8");

describe("phone composer (S2-09)", () => {
  it("a triple tap on Send starts one request", async () => {
    let calls = 0;
    let release!: () => void;
    const send = singleFlight(async () => {
      calls++;
      await new Promise<void>((r) => (release = r));
    });
    const a = send();
    void send();
    void send();
    expect(send.busy).toBe(true);
    release();
    await a;
    expect(calls).toBe(1);
    expect(send.busy).toBe(false);
    // Once the first one finished, the next tap sends again.
    const b = send();
    release();
    await b;
    expect(calls).toBe(2);
  });

  it("a failing send frees the guard", async () => {
    const send = singleFlight(async () => {
      throw new Error("x");
    });
    await expect(send()).rejects.toThrow("x");
    expect(send.busy).toBe(false);
  });

  it("the chat page uses the guard and keeps the draft per computer", () => {
    const src = read("chat.ts");
    expect(src).toMatch(/const send = singleFlight\(/);
    expect(src).toMatch(/app\.drafts\.get\(computerId\)/);
  });
});

describe("drafts and sign-out (items 12, 18)", () => {
  it("sign-out that could not reach the relay is remembered for the sign-in page, and drafts are dropped", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    app.drafts.set("c1", "half typed");
    (app.client as unknown as { logout: () => Promise<boolean> }).logout = async () => false;
    expect(await app.signOut()).toBe(false);
    expect(app.state.signedOutOffline).toBe(true);
    expect(app.drafts.size).toBe(0);
    (app.client as unknown as { logout: () => Promise<boolean> }).logout = async () => true;
    await app.signOut();
    expect(app.state.signedOutOffline).toBe(false);
  });

  it("the sign-in page shows the note", () => {
    const src = read("login.ts");
    expect(src).toMatch(/app\.state\.signedOutOffline \? banner\("warn", tr\("settings\.signedOutOffline"\)\)/);
  });
});

describe("a failed pairing link (item 5)", () => {
  it("is dropped, so the route guard no longer pins every page to the pairing page", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const link = { relayOrigin: app.origin, relayHost: "relay.example" } as unknown as ParsedLink;
    app.set({ pendingLink: link });
    (app as unknown as { ensureIdentity: () => Promise<never> }).ensureIdentity = async () => {
      throw new Error("declined");
    };
    await expect(app.pair({ kind: "link", link }, () => {})).rejects.toThrow("declined");
    expect(app.state.pendingLink).toBeNull();
  });

  it("a failed code pairing leaves a newer link alone", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const link = { relayOrigin: app.origin, relayHost: "relay.example" } as unknown as ParsedLink;
    app.set({ pendingLink: link });
    (app as unknown as { ensureIdentity: () => Promise<never> }).ensureIdentity = async () => {
      throw new Error("x");
    };
    await expect(app.pair({ kind: "code", code: "ABCDEFGHJK" }, () => {})).rejects.toThrow("x");
    expect(app.state.pendingLink).toBe(link);
  });

  it("the pairing Cancel starts disabled for a moment (item 11)", () => {
    expect(PAIR_CANCEL_ARM_MS).toBeGreaterThanOrEqual(300);
    expect(read("pair.ts")).toMatch(/disabled: true, "data-testid": "pair-cancel"/);
  });
});

describe("a chat or approvals URL for a computer that is not paired (item 4, S2-100)", () => {
  it("is recognised by the error code, not the message", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const e = await app.openComputer("0123456789abcdef0123456789abcdef").catch((x: unknown) => x);
    expect(e).toBeInstanceOf(RelayError);
    expect(openErrorText(e)).toEqual({ text: DICTIONARIES.en["chat.notPaired"], notPaired: true });
    expect(openErrorText(new RelayError(404, "NOT_PAIRED", "some other wording")).notPaired).toBe(true);
    expect(openErrorText(new RelayError(0, "NETWORK", "x")).notPaired).toBe(false);
  });

  it("both pages show the open error instead of spinning", () => {
    expect(read("chat.ts")).toMatch(/openError \? openErrorBanner\(openError, nav, open\)/);
    expect(read("approvals.ts")).toMatch(/openError \? openErrorBanner\(openError, nav, open\)/);
  });
});

describe("approval notices (item 14)", () => {
  it("expire, keep at most three, newest first", () => {
    const n = (at: number, text = String(at)) => ({ kind: "ok" as const, text, at });
    const now = 100_000;
    const list = [n(now), n(now - 1000), n(now - 2000), n(now - 3000), n(now - NOTICE_TTL_MS)];
    expect(liveNotices(list, now).map((x) => x.at)).toEqual([now, now - 1000, now - 2000]);
    expect(liveNotices(list, now).length).toBe(NOTICE_MAX);
    expect(liveNotices([n(now - NOTICE_TTL_MS - 1)], now)).toEqual([]);
  });

  it("name the item in both languages", () => {
    for (const k of ["approvals.approvedItem", "approvals.deniedItem", "approvals.goneItem", "approvals.handledElsewhereItem"]) {
      expect(DICTIONARIES.en[k], k).toContain("{name}");
      expect(DICTIONARIES.tr[k], k).toContain("{name}");
    }
  });
});

describe("settings (items 16, 24)", () => {
  it("says which account is signed in", () => {
    expect(accountLabel({ email: "a@example.com", github_linked: false })).toEqual({ key: "settings.signedInEmail", vars: { email: "a@example.com" } });
    expect(accountLabel({ email: null, github_linked: true })).toEqual({ key: "settings.signedInGithub", vars: {} });
    expect(accountLabel({ email: "a@example.com", github_linked: true })?.key).toBe("settings.signedInBoth");
    expect(accountLabel({ email: "", github_linked: false })).toBeNull();
    expect(accountLabel(null)).toBeNull();
  });

  it("the phone name counts characters, not UTF-16 units", () => {
    const emoji = "😀".repeat(70);
    expect([...clipCodePoints(emoji, 64)].length).toBe(64);
    expect(clipCodePoints("kişisel", 64)).toBe("kişisel");
    const src = read("account.ts");
    expect(src).not.toMatch(/maxlength: 64/);
    expect(src).toMatch(/clipCodePoints\(name\.value, NAME_MAX\)/);
  });
});

describe("long messages (item 21)", () => {
  it("are folded, short ones are not, and a surrogate pair is never cut", () => {
    expect(foldedText("hi")).toBeNull();
    const long = "x".repeat(LONG_MESSAGE_CHARS * 50);
    expect(foldedText(long)!.length).toBe(LONG_MESSAGE_CHARS);
    const emoji = "a" + "😀".repeat(LONG_MESSAGE_CHARS);
    const f = foldedText(emoji)!;
    expect(f.length).toBeLessThanOrEqual(LONG_MESSAGE_CHARS);
    const last = f.charCodeAt(f.length - 1);
    expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
  });
});

describe("language before sign-in (item 20)", () => {
  it("the sign-in page has a language picker", () => {
    expect(read("login.ts")).toMatch(/langPicker\(\)\)/);
  });
});

// ---- S2-97: chat scroll container and code contrast
function vars(css: string, dark: boolean): Record<string, string> {
  const block = dark ? /@media \(prefers-color-scheme: dark\)\s*\{\s*:root\s*\{([^}]*)\}/.exec(css)![1]! : /^:root\s*\{([^}]*)\}/m.exec(css)![1]!;
  const out: Record<string, string> = {};
  for (const m of block.matchAll(/--([\w-]+):\s*([^;]+);/g)) out[m[1]!] = m[2]!.trim();
  return out;
}
function lum(hex: string): number {
  const v = hex.replace("#", "");
  const c = [0, 2, 4].map((i) => parseInt(v.slice(i, i + 2), 16) / 255).map((x) => (x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0]! + 0.7152 * c[1]! + 0.0722 * c[2]!;
}
function contrast(a: string, b: string): number {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x! + 0.05) / (y! + 0.05);
}
function rule(css: string, selector: string): string {
  const i = css.indexOf(`${selector} {`);
  expect(i, selector).toBeGreaterThanOrEqual(0);
  return css.slice(i, css.indexOf("}", i));
}

describe("chat layout (S2-97)", () => {
  const css = read("remote.css");
  it("the chat page has a fixed height, so the message list scrolls by itself", () => {
    expect(rule(css, "#remote-root:has(.r-chat)")).toMatch(/height: calc\(100dvh/);
    expect(rule(css, ".r-chat")).toMatch(/min-height: 0/);
    expect(rule(css, ".r-msgs")).toMatch(/min-height: 0;.*overflow-y: auto/);
  });

  it("history and own messages jump to the newest", () => {
    const src = read("chat.ts");
    expect(src).toMatch(/drawMsgs\(true\);\s*drawState\(\);/);
    expect(src).toMatch(/model\.addOptimistic\(idem, text\);\s*drawMsgs\(true\);/);
  });

  it("code in the user's own bubble passes contrast in both themes", () => {
    const r = rule(css, ".r-msg.user pre");
    const bg = /background: var\(--([\w-]+)\)/.exec(r)![1]!;
    const fg = /color: var\(--([\w-]+)\)/.exec(r)![1]!;
    for (const dark of [false, true]) {
      const v = vars(css, dark);
      expect(contrast(v[fg]!, v[bg]!), dark ? "dark" : "light").toBeGreaterThanOrEqual(4.5);
    }
    // Code in assistant bubbles keeps a readable pair too.
    const base = rule(css, ".r-msg pre");
    expect(base).toMatch(/color: var\(--text\)/);
    for (const dark of [false, true]) {
      const v = vars(css, dark);
      expect(contrast(v.text!, v.bg!)).toBeGreaterThanOrEqual(4.5);
    }
  });
});

describe("phone and desktop show the same confirmation deadline (S2-42)", () => {
  it("a dangerous allow waiting for the computer counts down to the deadline the server gave", () => {
    const e = new GatewayRequestError("REMOTE_NEEDS_DESKTOP_CONFIRM", "waiting", { code: "REMOTE_NEEDS_DESKTOP_CONFIRM", approvalId: "a1", expiresAtMs: 1_120_000 });
    expect(e.needsDesktopConfirm).toBe(true);
    expect(e.confirmExpiresAtMs).toBe(1_120_000);
    expect(new GatewayRequestError("X", "y", { expiresAtMs: "soon" }).confirmExpiresAtMs).toBeNull();
    expect(cardDeadline({ expiresAtMs: 9_000_000, phase: "waiting-desktop", confirmBy: e.confirmExpiresAtMs })).toEqual({ at: 1_120_000, confirm: true });
    expect(cardDeadline({ expiresAtMs: 9_000_000, phase: "idle", confirmBy: 1_120_000 })).toEqual({ at: 9_000_000, confirm: false });
    expect(cardDeadline({ expiresAtMs: 9_000_000, phase: "waiting-desktop", confirmBy: null })).toEqual({ at: 9_000_000, confirm: false });
  });

  it("the desktop card's timeout is the server's", () => {
    const rs = readFileSync(new URL("../../../../../crates/pm-ui-server/src/remote.rs", import.meta.url), "utf8");
    const ms = Number(/pub const CONFIRM_TIMEOUT_MS: u64 = ([\d_]+);/.exec(rs)![1]!.replace(/_/g, ""));
    expect(CONFIRMATION_TIMEOUT_MS).toBe(ms);
  });
});
