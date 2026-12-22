// S2-168 and the phone side of S2-101: a computer that removed this phone shows as removed on Computers, with
// "Pair again" instead of Online and Chat. Checked without a DOM: the card state is a pure function, the rest is App.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { App, DEFAULT_CONFIG } from "./app.ts";
import { DICTIONARIES } from "./i18n.ts";
import { MemoryKV, type PinnedComputer } from "./key-store.ts";
import { computerCardState } from "./page-logic.ts";
import type { RelayDevice } from "./relay-client.ts";

const C1 = "a".repeat(32);
const C2 = "b".repeat(32);
const ME = "c".repeat(32);

const pinned = (id: string, name: string): PinnedComputer => ({ id, name, x25519Pub: "x", ed25519Pub: "e", pairedAt: 1000 });
const device = (id: string, kind: "desktop" | "phone", online = true): RelayDevice => ({ id, name: id.slice(0, 4), kind, ed25519_pub: "e", x25519_pub: "x", created_at: 1, last_seen: 2, revoked_at: null, online });

async function appWith(computers: PinnedComputer[]): Promise<App> {
  const app = new App(DEFAULT_CONFIG, new MemoryKV());
  for (const c of computers) await app.keys.pinComputer(app.origin, c);
  app.set({ computers: await app.keys.listComputers(app.origin) });
  return app;
}

const setIdentity = (app: App, deviceId: string) => app.set({ identity: { deviceId } as unknown as App["state"]["identity"] });
const stubList = (app: App, list: () => Promise<RelayDevice[]>) => ((app.client as unknown as { listDevices: typeof list }).listDevices = list);

describe("computer card state", () => {
  it("a removed computer is never Online and offers Pair again, not Chat", () => {
    expect(computerCardState({ online: true }, { removedAt: 5 })).toEqual({ status: "removed", action: "pairAgain" });
    expect(computerCardState({ online: false }, { removedAt: 5 })).toEqual({ status: "removed", action: "pairAgain" });
  });
  it("other cards are unchanged", () => {
    expect(computerCardState({ online: true }, {})).toEqual({ status: "online", action: "chat" });
    expect(computerCardState({ online: false }, {})).toEqual({ status: "offline", action: "chat" });
    expect(computerCardState({ online: true }, undefined)).toEqual({ status: "online", action: "pair" });
  });
});

describe("a gateway close of kind revoked (S2-168)", () => {
  it("marks that computer removed, keeps the others, and survives a reload", async () => {
    const app = await appWith([pinned(C1, "Office"), pinned(C2, "Laptop")]);
    await app.noteComputerRemoved(C1);
    const one = app.state.computers.find((c) => c.id === C1);
    expect(one?.removedAt).toBeGreaterThan(0);
    expect(app.state.computers.find((c) => c.id === C2)?.removedAt).toBeUndefined();
    expect(computerCardState(device(C1, "desktop", true), one)).toEqual({ status: "removed", action: "pairAgain" });
    // Stored, so a reload of the app still shows it as removed.
    expect((await app.keys.listComputers(app.origin)).find((c) => c.id === C1)?.removedAt).toBe(one?.removedAt);
  });

  it("pairing again or a working connection clears the mark", async () => {
    const app = await appWith([pinned(C1, "Office"), pinned(C2, "Laptop")]);
    await app.noteComputerRemoved(C1);
    await app.noteComputerRemoved(C2);
    await app.keys.pinComputer(app.origin, pinned(C1, "Office"));
    await app.keys.touchComputer(app.origin, C2, 2000);
    const list = await app.keys.listComputers(app.origin);
    expect(list.every((c) => !c.removedAt)).toBe(true);
  });

  it("a computer that is not paired here is ignored", async () => {
    const app = await appWith([pinned(C1, "Office")]);
    await app.noteComputerRemoved(C2);
    expect(await app.keys.listComputers(app.origin)).toHaveLength(1);
  });

  it("the live session reports a revoked close to the app, only for the current session", () => {
    const src = readFileSync(new URL("./app.ts", import.meta.url), "utf8");
    expect(src).toMatch(/detail\.kind === "revoked" && this\.gateway === g\) void this\.noteComputerRemoved\(id\)/);
  });

  it("the Computers page draws the removed card from the shared card state", () => {
    const src = readFileSync(new URL("../pages/remote/computers.ts", import.meta.url), "utf8");
    expect(src).toMatch(/computerCardState\(d, pinned\)/);
    expect(src).toMatch(/tr\("computers\.removed"\)/);
    expect(src).toMatch(/tr\("computers\.pairAgain"\)/);
  });

  it("has English and Turkish text", () => {
    for (const k of ["computers.removed", "computers.removedHint", "computers.pairAgain", "activity.kind.removed"]) {
      expect(DICTIONARIES.en[k], k).toBeTruthy();
      expect(DICTIONARIES.tr[k], k).toBeTruthy();
      expect(DICTIONARIES.tr[k], k).not.toBe(DICTIONARIES.en[k]);
    }
  });
});

describe("this phone revoked on the relay (S2-101, phone side)", () => {
  it("the next device list without this phone marks every pinned computer removed", async () => {
    const app = await appWith([pinned(C1, "Office"), pinned(C2, "Laptop")]);
    setIdentity(app, ME);
    stubList(app, async () => [device(C1, "desktop"), device(C2, "desktop")]);
    await app.refreshDevices();
    expect(app.state.computers.every((c) => c.removedAt)).toBe(true);
    expect(app.activity[0]?.kind).toBe("removed");
  });

  it("nothing changes while this phone is still listed", async () => {
    const app = await appWith([pinned(C1, "Office")]);
    setIdentity(app, ME);
    stubList(app, async () => [device(C1, "desktop"), device(ME, "phone")]);
    await app.refreshDevices();
    expect(app.state.computers[0]?.removedAt).toBeUndefined();
  });

  it("a key enrolled while the list was on its way is not taken as removed", async () => {
    const app = await appWith([pinned(C1, "Office")]);
    setIdentity(app, ME);
    stubList(app, async () => {
      // Pairing replaced the identity meanwhile (a new key gets a new device id).
      setIdentity(app, "d".repeat(32));
      return [device(C1, "desktop")];
    });
    await app.refreshDevices();
    expect(app.state.computers[0]?.removedAt).toBeUndefined();
  });

  it("a phone without an identity, or an unreachable relay, marks nothing", async () => {
    const app = await appWith([pinned(C1, "Office")]);
    stubList(app, async () => [device(C1, "desktop")]);
    await app.refreshDevices();
    setIdentity(app, ME);
    stubList(app, async () => {
      throw new Error("offline");
    });
    await expect(app.refreshDevices()).rejects.toThrow("offline");
    expect(app.state.computers[0]?.removedAt).toBeUndefined();
  });

  it("the Computers page checks again every 8 s, inside the 10 s the task allows", () => {
    const src = readFileSync(new URL("../pages/remote/computers.ts", import.meta.url), "utf8");
    expect(src).toMatch(/timer = setTimeout\(load, 8000\)/);
  });
});
