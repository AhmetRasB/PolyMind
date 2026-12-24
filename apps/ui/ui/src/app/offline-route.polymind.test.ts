// S2-102: a page whose code cannot be fetched opens with an offline state and becomes the page when it can be loaded.
import { describe, expect, it, vi } from "vitest";
import { page as debugPage } from "../pages/debug/route.ts";
import { page as logsPage } from "../pages/logs/route.ts";
import { page as usagePage } from "../pages/usage/route.tsx";
import { importWhenReachable, loadRouteOrOffline, waitForRouteModule } from "./offline-route.tsx";

const unreachable = () => new TypeError("Failed to fetch dynamically imported module: /assets/page.js");
const realPage = { renderSolid: () => undefined };

describe("loadRouteOrOffline", () => {
  it("returns the page itself when its code loads", async () => {
    await expect(loadRouteOrOffline(async () => realPage)).resolves.toBe(realPage);
  });

  it("opens the route with a stand-in page when the code cannot be fetched", async () => {
    const module = await loadRouteOrOffline(() => Promise.reject(unreachable()));
    expect(module).not.toBe(realPage);
    expect(typeof module.renderSolid).toBe("function");
  });

  it("does not hide an error of the page's own code", async () => {
    await expect(loadRouteOrOffline(() => Promise.reject(new Error("bug")))).rejects.toThrow("bug");
  });
});

describe("importWhenReachable", () => {
  const { signal } = new AbortController();

  it("loads again after the server is back", async () => {
    const load = vi.fn(async () => "code").mockRejectedValueOnce(unreachable());
    const retry = vi.fn((_error: unknown, again: () => unknown) => Promise.resolve(again()));
    await expect(importWhenReachable(load, signal, retry as never)).resolves.toBe("code");
    expect(retry).toHaveBeenCalledTimes(1);
  });

  it("throws an error that is not about fetching the code", async () => {
    await expect(importWhenReachable(() => Promise.reject(new Error("bug")), signal)).rejects.toThrow("bug");
  });
});

describe("waitForRouteModule", () => {
  it("hands over the page once it can be loaded", async () => {
    const done = { loaded: vi.fn(), failed: vi.fn() };
    const load = vi.fn(async () => realPage);
    waitForRouteModule(unreachable(), load, done, (_error, again) => Promise.resolve(again()));
    await vi.waitFor(() => expect(done.loaded).toHaveBeenCalledWith(realPage));
    expect(done.failed).not.toHaveBeenCalled();
  });

  it("reports a page that still cannot be loaded", async () => {
    const done = { loaded: vi.fn(), failed: vi.fn() };
    const error = unreachable();
    waitForRouteModule(error, async () => realPage, done, () => Promise.reject(error));
    await vi.waitFor(() => expect(done.failed).toHaveBeenCalledWith(error));
  });

  it("says nothing after the user left the page", async () => {
    const done = { loaded: vi.fn(), failed: vi.fn() };
    const gate = Promise.withResolvers<void>();
    const stop = waitForRouteModule(unreachable(), async () => realPage, done, async (_error, again) => {
      await gate.promise;
      return again();
    });
    stop();
    gate.resolve();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(done.loaded).not.toHaveBeenCalled();
    expect(done.failed).not.toHaveBeenCalled();
  });
});

describe("Debug, Logs and Usage", () => {
  it("keep their route ids and load through the offline stand-in", () => {
    expect([debugPage.id, logsPage.id, usagePage.id]).toEqual(["debug", "logs", "usage"]);
    for (const page of [debugPage, logsPage, usagePage]) {
      expect(String(page.component)).toContain("loadRouteOrOffline");
    }
  });
});
