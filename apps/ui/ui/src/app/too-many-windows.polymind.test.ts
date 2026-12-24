// S2-78: the server takes no further window (close 1013). The window says so, offers "Try again" and keeps trying.
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import {
  isTooManyConnectionsClose,
  isTooManyConnectionsFailure,
} from "../api/gateway-connect-errors.ts";
import { resolveLoginFailureFeedback } from "../components/login-gate-feedback.ts";
import { openBrowserModules } from "../pages/chat/browser-modules.test-support.ts";
import { localizeServerError } from "../polymind/common/server-errors.ts";
import type { BootRecord } from "./boot-record.ts";
import { subscribeWarmBootConnection } from "./bootstrap-warm-boot.ts";
import { createGatewayStoreTestStore, stubGatewayStoreTestGlobals } from "./gateway-store.test-support.ts";

const EN = "Too many Polymind windows are open. Close one, then try again.";
const TR = "Çok fazla Polymind penceresi açık. Birini kapatıp yeniden deneyin.";
const refused = { code: 1013, reason: "too many connections", willRetry: true };

describe("the refused connection", () => {
  beforeEach(() => stubGatewayStoreTestGlobals());
  afterEach(() => vi.unstubAllGlobals());

  function refusedStore() {
    const store = createGatewayStoreTestStore();
    store.gateway.start();
    return { ...store, options: store.current().testOptions };
  }

  it("is published with its reason, and the automatic retry goes on", () => {
    const { gateway, options, current } = refusedStore();
    options.onClose?.(refused);
    options.onReconnectScheduled?.(800);
    expect(gateway.snapshot).toMatchObject({ phase: "connecting", lastError: EN, lastErrorCode: "GATEWAY_BUSY" });
    expect(isTooManyConnectionsFailure(gateway.snapshot)).toBe(true);
    expect(gateway.snapshot.reconnectAt).toBeGreaterThan(0);
    // the reason stays while the next attempt runs, so the screen does not flicker
    options.onConnecting?.();
    expect(isTooManyConnectionsFailure(gateway.snapshot)).toBe(true);
    expect(current().stopped).toBe(0);
    gateway.stop();
  });

  it("is not mixed up with other closes", () => {
    const { gateway, options } = refusedStore();
    for (const close of [
      { ...refused, reason: "slow consumer" },
      { ...refused, code: 1001, reason: "too many unfinished connections" },
      { code: 1006, reason: "", willRetry: true, busy: true },
    ]) {
      options.onClose?.(close);
      expect(isTooManyConnectionsFailure(gateway.snapshot)).toBe(false);
    }
    expect(isTooManyConnectionsClose(1013, "too many connections")).toBe(true);
    gateway.stop();
  });

  it("does not reject a warm start: deleting its record would disconnect the other windows", () => {
    const { gateway, options } = refusedStore();
    const rejected = vi.fn();
    const record = { version: 2, scope: "s", profileId: null, recoveryScope: "local", authMethod: "token" };
    const stop = subscribeWarmBootConnection(gateway, record as unknown as BootRecord, rejected);
    options.onClose?.(refused);
    expect(rejected).not.toHaveBeenCalled();
    stop();
    gateway.stop();
  });
});

describe("the sign-in screen", () => {
  it("shows the same text instead of the network help", () => {
    for (const reconnectPending of [true, false]) {
      const feedback = resolveLoginFailureFeedback({
        connected: false,
        lastError: EN,
        lastErrorCode: "GATEWAY_BUSY",
        hasToken: true,
        hasPassword: false,
        reconnectPending,
      });
      expect(feedback).toMatchObject({ kind: "busy", steps: [] });
      expect(`${feedback?.title} ${feedback?.summary}`).toBe(EN);
    }
  });
});

describe("the connection screen", () => {
  type Support = typeof import("./too-many-windows.test-support.ts");
  let modules: Awaited<ReturnType<typeof openBrowserModules>>;
  let support: Support;
  beforeAll(async () => {
    modules = await openBrowserModules();
    support = await modules.load<Support>("/src/app/too-many-windows.test-support.ts");
  }, 120_000);
  afterAll(() => modules.close());

  it.each([
    ["en", EN, "Try again"],
    ["tr", TR, "Tekrar dene"],
  ])("says it in %s and offers a retry, also during an attempt", async (locale, text, action) => {
    expect(localizeServerError("gateway closed (1013): too many connections", locale as "en" | "tr")).toBe(text);
    for (const retryPending of [false, true]) {
      const onRetry = vi.fn();
      const view = await support.openConnectionView(locale, { tooManyConnections: true, retryPending, onRetry });
      const shown = ["h1", "p"].map((tag) => view.container.querySelector(tag)?.textContent).join(" ");
      expect(shown).toBe(text);
      const button = view.container.querySelector<HTMLButtonElement>("button");
      expect(button?.textContent).toBe(action);
      button!.click();
      expect(onRetry).toHaveBeenCalledTimes(1);
      view.unmount();
    }
  });

  it("keeps the old text for a server that only does not answer", async () => {
    const view = await support.openConnectionView("en", {});
    expect(view.container.querySelector("h1")?.textContent).toBe("Still connecting");
    expect(view.container.querySelector("button")).toBeNull();
    view.unmount();
  });
});
