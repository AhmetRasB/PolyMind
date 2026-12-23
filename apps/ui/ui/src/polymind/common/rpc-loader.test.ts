import { describe, expect, it } from "vitest";
import { createLoader, createReadyGate, isProjectsChange } from "./rpc.ts";

describe("isProjectsChange", () => {
  it("is true only for a change of the project list", () => {
    expect(isProjectsChange("sessions.changed", { reason: "projects", ts: 1 })).toBe(true);
    expect(isProjectsChange("sessions.changed", { reason: "profile-identity" })).toBe(false);
    expect(isProjectsChange("sessions.changed", undefined)).toBe(false);
    expect(isProjectsChange("polymind.memory.changed", { reason: "projects" })).toBe(false);
  });
});

describe("createLoader", () => {
  it("joins quick repeated clicks into one request (no double submit)", async () => {
    let calls = 0;
    let release!: (v: number) => void;
    const L = createLoader(() => {
      calls += 1;
      return calls === 1 ? new Promise<number>((resolve) => (release = resolve)) : Promise.resolve(calls);
    });
    const a = L.load();
    const b = L.load();
    const c = L.load();
    expect(calls).toBe(1);
    release(7);
    await Promise.all([a, b, c]);
    expect(L.data()).toBe(7);
    await L.load();
    expect(calls).toBe(2);
  });

  it("shows the mapped text when the gateway is not connected", async () => {
    const L = createLoader<number>(() => Promise.reject(new Error("gateway not connected")));
    await L.load();
    expect(L.error()).toMatch(/Polymind is not connected|Polymind'e şu an bağlı değil/);
  });
});

describe("createReadyGate", () => {
  it("skips ready edges that come right after a load, unless that load failed", () => {
    let t = 1_000;
    const gate = createReadyGate(3_000, () => t);
    expect(gate(false)).toBe(true);
    t += 200;
    expect(gate(false)).toBe(false);
    t += 200;
    expect(gate(true)).toBe(true);
    t += 3_500;
    expect(gate(false)).toBe(true);
  });
});
