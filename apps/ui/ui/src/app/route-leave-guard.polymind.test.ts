import { describe, expect, it, vi } from "vitest";
import type { RouteLocation } from "@openclaw/uirouter";
import { blockingRouteLeaveGuard, registerRouteLeaveGuard } from "./route-leave-guard.ts";

const at = (pathname: string) => ({ pathname, search: "", hash: "" }) as unknown as RouteLocation;

describe("route leave guard", () => {
  it("asks once when a second navigation comes while the question is open", async () => {
    let answer: (ok: boolean) => void = () => undefined;
    const confirm = vi.fn(() => new Promise<boolean>((r) => { answer = r; }));
    const stop = registerRouteLeaveGuard({ blocks: (next) => next.pathname !== "/code", confirm });
    const guard = blockingRouteLeaveGuard(at("/chat"));
    expect(guard).toBeDefined();
    expect(blockingRouteLeaveGuard(at("/code"))).toBeUndefined();
    const first = guard!.confirm();
    const second = guard!.confirm();
    await Promise.resolve();
    answer(true);
    await expect(first).resolves.toBe(true);
    await expect(second).resolves.toBe(true);
    expect(confirm).toHaveBeenCalledTimes(1);
    // the next navigation asks again
    const third = guard!.confirm();
    await Promise.resolve();
    answer(false);
    await expect(third).resolves.toBe(false);
    expect(confirm).toHaveBeenCalledTimes(2);
    stop();
    expect(blockingRouteLeaveGuard(at("/chat"))).toBeUndefined();
  });

  it("a dialog that fails counts as staying on the page", async () => {
    const stop = registerRouteLeaveGuard({ blocks: () => true, confirm: () => Promise.reject(new Error("closed")) });
    await expect(blockingRouteLeaveGuard(at("/x"))!.confirm()).resolves.toBe(false);
    stop();
  });
});
