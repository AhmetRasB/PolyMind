import { describe, expect, it } from "vitest";
import type { ApplicationContext } from "../../app/context-types.ts";
import { bindApp, data, load, loadError, loading, pairings } from "./store.ts";

type Pending = { method: string; resolve: (v: unknown) => void; reject: (e: unknown) => void };

function fakeApp() {
  const pending: Pending[] = [];
  const client = {
    request: (method: string) => new Promise((resolve, reject) => pending.push({ method, resolve, reject })),
  };
  const app = {
    gateway: {
      snapshot: { client, phase: "connected" },
      subscribe: () => () => {},
      subscribeEvents: () => () => {},
    },
  } as unknown as ApplicationContext;
  return { app, pending };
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
