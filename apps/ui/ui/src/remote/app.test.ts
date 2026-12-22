import { describe, expect, it } from "vitest";
import { App, DEFAULT_CONFIG, parseRoute, routeHash } from "./app.ts";
import type { GatewaySession } from "./gateway-lite.ts";
import { MemoryKV } from "./key-store.ts";

const C = "0123456789abcdef0123456789abcdef";

describe("routes", () => {
  it("parses computer, approval and push deep-link routes and round-trips them", () => {
    expect(parseRoute(`#/c/${C}`)).toEqual({ name: "chat", c: C });
    expect(parseRoute(`#/c/${C}/approvals`)).toEqual({ name: "approvals", c: C });
    expect(parseRoute(`#/approval/ap1?c=${C}`)).toEqual({ name: "approvals", c: C, focus: "ap1" });
    expect(parseRoute("#/approval/ap1?c=nothex")).toEqual({ name: "computers" });
    expect(parseRoute("#/c/XYZ")).toEqual({ name: "computers" });
    expect(parseRoute("")).toEqual({ name: "computers" });
    for (const h of [`#/c/${C}`, `#/c/${C}/approvals`, "#/pair", "#/settings", "#/"]) expect(routeHash(parseRoute(h))).toBe(h);
  });
});

describe("App.openComputer", () => {
  const fakeGateway = (status: string) => {
    let stopped = false;
    return { g: { status, stop: () => void (stopped = true) } as unknown as GatewaySession, stopped: () => stopped };
  };

  it("reuses a live session to the same computer", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const f = fakeGateway("ready");
    app.gateway = f.g;
    app.state.activeComputer = C;
    expect(await app.openComputer(C)).toBe(f.g);
    expect(f.stopped()).toBe(false);
  });

  it("does not hand back a session that ended fatally: it is stopped and a fresh one is attempted", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    const f = fakeGateway("fatal");
    app.gateway = f.g;
    app.state.activeComputer = C;
    // The computer is not pinned in this test, so the fresh attempt fails with NOT_PAIRED instead of reusing the dead one.
    await expect(app.openComputer(C)).rejects.toMatchObject({ code: "NOT_PAIRED" });
    expect(f.stopped()).toBe(true);
    expect(app.gateway).toBeNull();
    expect(app.state.gateway).toBe("idle");
  });

  it("cancelling during enrolment stops the pairing before any relay call", async () => {
    const app = new App(DEFAULT_CONFIG, new MemoryKV());
    let lookups = 0;
    (app as unknown as { ensureIdentity: () => Promise<unknown> }).ensureIdentity = async () => {
      app.cancelPairing();
      return { deviceId: "d", accountId: "a", name: "n", keys: { ed25519Seed: new Uint8Array(32), x25519Private: new Uint8Array(32) }, ed25519Pub: new Uint8Array(32), x25519Pub: new Uint8Array(32) };
    };
    (app.client as unknown as { lookupOffer: () => Promise<never> }).lookupOffer = async () => {
      lookups++;
      throw new Error("must not be called");
    };
    await expect(app.pair({ kind: "code", code: "ABCDEFGHJK" }, () => {})).rejects.toMatchObject({ code: "PAIR_ABORTED" });
    expect(lookups).toBe(0);
  });
});
