import { afterEach, describe, expect, it, vi } from "vitest";
import type { ApplicationContext } from "../../app/context-types.ts";
import type { UpdateState } from "./logic.ts";
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => String(e) }));
vi.mock("../../lib/gateway-methods.ts", () => ({
  isGatewayMethodAdvertised: (host: { hello?: { features?: { methods?: string[] } } }, method: string) =>
    host.hello?.features?.methods?.includes(method) ?? null,
}));

import { checkNow, installAndRestart, resetUpdateStoreForTests, startUpdateWatcher, updateState } from "./store.ts";

const base: UpdateState = {
  supported: true, current: "1.0.0", lastChecked: null, autoCheck: true, available: true, version: "1.1.0", notes: null,
  skippedVersion: null, snoozedUntil: null, notify: true, phase: "idle", installVersion: null, progress: null, error: null,
  checkError: null, running: { total: 0, chat: 0, council: 0, recording: 0, automation: 0 }, updated: null,
};

function fakeApp(request: (method: string, params: unknown) => Promise<unknown>) {
  const client = { request: vi.fn(request) };
  const app = {
    gateway: {
      snapshot: { phase: "connected", client, hello: { features: { methods: ["polymind.update.status", "polymind.update.check", "polymind.update.install"] } } },
      subscribe: () => () => undefined,
      subscribeEvents: () => () => undefined,
    },
  } as unknown as ApplicationContext;
  return { app, client };
}

afterEach(() => {
  resetUpdateStoreForTests();
  vi.useRealTimers();
});

describe("update store", () => {
  it("a second click while installing does not start a second install", async () => {
    let release: (v: unknown) => void = () => undefined;
    const { app, client } = fakeApp((method) =>
      method === "polymind.update.install"
        ? new Promise((r) => { release = r; })
        : Promise.resolve(base),
    );
    startUpdateWatcher(app);
    const first = installAndRestart();
    const second = installAndRestart();
    release({ ...base, phase: "downloading" });
    await Promise.all([first, second]);
    expect(client.request.mock.calls.filter(([m]) => m === "polymind.update.install")).toHaveLength(1);
    expect(updateState()?.phase).toBe("downloading");
  });

  it("a background check that cannot reach the server waits before trying again", async () => {
    vi.useFakeTimers();
    const { app, client } = fakeApp((method) =>
      method === "polymind.update.check" ? Promise.reject(new Error("not connected")) : Promise.resolve(base),
    );
    startUpdateWatcher(app);
    await checkNow(true);
    const checks = () => client.request.mock.calls.filter(([m]) => m === "polymind.update.check").length;
    expect(checks()).toBe(1);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(checks()).toBe(1);
    await vi.advanceTimersByTimeAsync(5 * 60_000);
    expect(checks()).toBe(2);
  });
});
