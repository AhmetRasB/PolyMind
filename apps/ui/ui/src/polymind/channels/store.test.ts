import { describe, expect, it, vi } from "vitest";
import type { ApplicationContext } from "../../app/context-types.ts";
import { bindApp, data, load, loadError, loading, pairings } from "./store.ts";

type Pending = { method: string; resolve: (v: unknown) => void; reject: (e: unknown) => void };

function fakeApp() {
  const pending: Pending[] = [];
  const listeners: ((e: unknown) => void)[] = [];
  const client = {
    request: (method: string) => new Promise((resolve, reject) => pending.push({ method, resolve, reject })),
  };
  const app = {
    gateway: {
      snapshot: { client, phase: "connected" },
      subscribe: () => () => {},
      subscribeEvents: (fn: (e: unknown) => void) => {
        listeners.push(fn);
        return () => {};
      },
    },
  } as unknown as ApplicationContext;
  return { app, pending, emit: (e: unknown) => listeners.forEach((fn) => fn(e)) };
}

const view = (name: string) => ({
  runtime: "attached",
  apiServerRunning: false,
  kinds: [],
  channels: [{ id: name, name }],
  agents: [],
  pendingPairings: 0,
  limits: { pendingPerChannel: 20, ttlMs: 600000 },
  ts: 0,
});

const settle = () => new Promise((r) => setTimeout(r, 0));

describe("channels store load", () => {
  it("never lets an older answer overwrite a newer one", async () => {
    const { app, pending } = fakeApp();
    bindApp(app);
    const first = load();
    const second = load(true);
    // second (newest) answers first
    pending[2]!.resolve(view("new"));
    pending[3]!.resolve({ requests: [] });
    await second;
    pending[0]!.resolve(view("old"));
    pending[1]!.resolve({ requests: [{ channelId: "old", code: "1" }] });
    await first;
    await settle();
    expect(data()?.channels[0]?.name).toBe("new");
    expect(pairings()).toEqual([]);
    expect(loading()).toBe(false);
  });

  it("shows a load error, then clears it when a later quiet load succeeds", async () => {
    const { app, pending } = fakeApp();
    bindApp(app);
    const failing = load();
    pending[0]!.reject(new Error("boom"));
    pending[1]!.resolve({ requests: [] });
    await failing;
    expect(loadError()).toBeTruthy();
    const ok = load(true);
    pending[2]!.resolve(view("x"));
    pending[3]!.resolve({});
    await ok;
    expect(loadError()).toBeNull();
    expect(pairings()).toEqual([]);
  });
});

describe("channels store, fresh module", () => {
  async function fresh() {
    vi.resetModules();
    return import("./store.ts");
  }

  it("reports a background failure when nothing was loaded yet", async () => {
    const store = await fresh();
    const { app, pending } = fakeApp();
    store.bindApp(app);
    const quiet = store.load(true);
    pending[0]!.reject(new Error("gateway went away"));
    pending[1]!.resolve({ requests: [] });
    await quiet;
    await settle();
    expect(store.loadError()).toBeTruthy();
  });

  it("does not bring back the test result of a channel deleted while it was tested", async () => {
    const store = await fresh();
    const { app, pending } = fakeApp();
    store.bindApp(app);
    const testing = store.testChannel("a");
    await settle();
    expect(store.tests()["a"]).toBe("running");
    const removing = store.removeChannel("a");
    pending[1]!.resolve({ ok: true });
    await settle();
    pending[2]!.resolve(view("b"));
    pending[3]!.resolve({ requests: [] });
    await removing;
    pending[0]!.resolve({ ok: true, detail: "", identity: null, simulated: false, ms: 1, testedAt: 1 });
    await settle();
    pending[4]!.resolve(view("b"));
    pending[5]!.resolve({ requests: [] });
    await testing;
    await settle();
    expect(store.tests()["a"]).toBeUndefined();
  });

  it("reloads on change events only while a Channels page is open", async () => {
    const store = await fresh();
    const { app, pending, emit } = fakeApp();
    store.bindApp(app);
    emit({ event: store.EVENT });
    expect(pending).toHaveLength(0);
    const release = store.activate();
    emit({ event: store.EVENT });
    expect(pending.map((p) => p.method)).toEqual([store.METHOD.list, store.METHOD.pairings]);
    release();
    release();
    emit({ event: store.EVENT });
    expect(pending).toHaveLength(2);
  });

  it("sends one test for two clicks in the same tick", async () => {
    const store = await fresh();
    const { app, pending } = fakeApp();
    store.bindApp(app);
    const a = store.testChannel("a");
    const b = store.testChannel("a");
    await settle();
    expect(pending.filter((p) => p.method === store.METHOD.test)).toHaveLength(1);
    pending[0]!.resolve({ ok: false, detail: "No token is stored for this channel.", identity: null, simulated: true, ms: 0, testedAt: 1 });
    await settle();
    pending[1]!.resolve(view("a"));
    pending[2]!.resolve({ requests: [] });
    await Promise.all([a, b]);
    expect(store.tests()["a"]).toMatchObject({ ok: false, detail: "No token is stored for this channel." });
  });

  it("shows its own sentence instead of the client's English offline error", async () => {
    const store = await fresh();
    expect(store.errorText(new Error("gateway not connected"))).not.toMatch(/gateway not connected/);
    expect(store.errorText(new Error("That channel no longer exists."))).toBe("That channel no longer exists.");
  });
});

describe("channels.save refusals (S2-172)", () => {
  it("are worded by code, not by the server's text", async () => {
    const { errorText } = await import("./store.ts");
    const { tc } = await import("./strings.ts");
    const coded = (code: string, message: string) => Object.assign(new Error(message), { details: { code } });
    expect(errorText(coded("private_network_url", "Giden adres..."))).toBe(tc("errPrivateUrl"));
    expect(errorText(coded("unknown_model", "That model is not known"))).toBe(tc("errUnknownModel"));
  });
});
