import { afterEach, describe, expect, it, vi } from "vitest";
import type { ApplicationContext } from "../../app/context-types.ts";
import type { UpdateState } from "./logic.ts";
vi.mock("../../lib/format-error.ts", () => ({ formatUiError: (e: unknown) => String(e) }));
vi.mock("../../lib/gateway-methods.ts", () => ({
  isGatewayMethodAdvertised: (host: { hello?: { features?: { methods?: string[] } } }, method: string) =>
    host.hello?.features?.methods?.includes(method) ?? null,
}));

import { checkNow, installAndRestart, resetUpdateStoreForTests, retryInstall, startUpdateWatcher, updateCallError, updateState } from "./store.ts";

const base: UpdateState = {
  supported: true, current: "1.0.0", lastChecked: null, autoCheck: true, available: true, version: "1.1.0", notes: null,
  skippedVersion: null, snoozedUntil: null, notify: true, phase: "idle", installVersion: null, progress: null, error: null,
  checkError: null, running: { total: 0, chat: 0, council: 0, recording: 0, automation: 0 }, updated: null,
};

function fakeApp(request: (method: string, params: unknown) => Promise<unknown>) {
  const client = { request: vi.fn(request) };
  const app = {
    gateway: {
      snapshot: { phase: "connected", client, hello: { features: { methods: ["polymind.update.status", "polymind.update.check", "polymind.update.install", "polymind.update.restart"] } } },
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

  it("asks for the switch before an automatic check: it may be off since, in another window", async () => {
    vi.useFakeTimers();
    let autoCheck = true;
    const { app, client } = fakeApp(() => Promise.resolve({ ...base, autoCheck }));
    startUpdateWatcher(app);
    await vi.advanceTimersByTimeAsync(0);
    autoCheck = false;
    await vi.advanceTimersByTimeAsync(60_000);
    expect(client.request.mock.calls.filter(([m]) => m === "polymind.update.check")).toHaveLength(0);
    expect(updateState()?.autoCheck).toBe(false);
  });

  it("keeps the install request open for the whole download (no 60 s reply limit)", async () => {
    const { app, client } = fakeApp((method) =>
      Promise.resolve(method === "polymind.update.install" ? { ...base, phase: "failed", error: { code: "network", detail: "x" } } : base),
    );
    startUpdateWatcher(app);
    await installAndRestart();
    const install = client.request.mock.calls.find(([m]) => m === "polymind.update.install") as unknown[] | undefined;
    expect(install?.[2]).toEqual({ detachedCommand: true });
    const status = client.request.mock.calls.find(([m]) => m === "polymind.update.status") as unknown[] | undefined;
    expect(status?.[2]).toBeUndefined();
  });

  it("retrying after a failed relaunch restarts again instead of downloading again", async () => {
    vi.useFakeTimers();
    const failed: UpdateState = { ...base, phase: "failed", error: { code: "other", detail: "Polymind did not restart." } };
    const { app, client } = fakeApp((method) =>
      Promise.resolve(method === "polymind.update.restart" ? { ...failed, phase: "restarting", error: null } : failed),
    );
    startUpdateWatcher(app);
    await vi.advanceTimersByTimeAsync(0);
    expect(updateState()?.phase).toBe("failed");
    const done = retryInstall();
    await vi.advanceTimersByTimeAsync(300);
    await done;
    const methods = client.request.mock.calls.map(([m]) => m);
    expect(methods).toContain("polymind.update.restart");
    expect(methods).not.toContain("polymind.update.install");
  });

  it("shows the server's refusal as text", async () => {
    const { app } = fakeApp((method) =>
      method === "polymind.update.install" ? Promise.reject(new Error("An update is already being installed.")) : Promise.resolve(base),
    );
    startUpdateWatcher(app);
    await installAndRestart();
    expect(updateCallError()).toBe("An update is already being installed.");
  });
});

describe("undo Later (S2-136)", () => {
  it("unsnoozeVersion sends snooze:false and shows the reminder state the server returns", async () => {
    const { unsnoozeVersion } = await import("./store.ts");
    const { app, client } = fakeApp((method) =>
      method === "polymind.update.snooze" ? Promise.resolve({ ...base, snoozedUntil: null, notify: true }) : Promise.resolve({ ...base, snoozedUntil: 123 }),
    );
    startUpdateWatcher(app);
    await unsnoozeVersion("1.1.0");
    expect(client.request.mock.calls.find(([m]) => m === "polymind.update.snooze")?.[1]).toEqual({ version: "1.1.0", snooze: false });
    expect(updateState()?.snoozedUntil).toBeNull();
    expect(updateState()?.notify).toBe(true);
  });
});
