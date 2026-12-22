import { describe, expect, it, vi } from "vitest";
import {
  isServiceWorkerFetchRefused,
  reportServiceWorkerRegistrationError,
} from "./sw-registration-log.ts";

const refused = () =>
  new TypeError(
    "Failed to register a ServiceWorker for scope ('http://127.0.0.1:1/') with script " +
      "('http://127.0.0.1:1/sw.js?v=x'): An unknown error occurred when fetching the script.",
  );

function memoryFlags() {
  const store = new Map<string, string>();
  return {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => void store.set(key, value),
  };
}

describe("service worker registration errors", () => {
  it("recognises a browser that refuses the worker script", () => {
    expect(isServiceWorkerFetchRefused(refused())).toBe(true);
    expect(isServiceWorkerFetchRefused(new TypeError("A bad HTTP response code (404)"))).toBe(false);
    expect(isServiceWorkerFetchRefused(new Error("An unknown error occurred when fetching the script"))).toBe(
      false,
    );
  });

  it("notes a refused worker once per tab session, never as a warning", () => {
    const logger = { info: vi.fn(), warn: vi.fn() };
    const flags = memoryFlags();
    reportServiceWorkerRegistrationError(refused(), logger, flags);
    reportServiceWorkerRegistrationError(refused(), logger, flags);
    reportServiceWorkerRegistrationError(refused(), logger, flags);
    expect(logger.warn).not.toHaveBeenCalled();
    expect(logger.info).toHaveBeenCalledTimes(1);
  });

  it("still warns about other registration errors", () => {
    const logger = { info: vi.fn(), warn: vi.fn() };
    const error = new DOMException("scope not allowed", "SecurityError");
    reportServiceWorkerRegistrationError(error, logger, memoryFlags());
    expect(logger.warn).toHaveBeenCalledWith("OpenClaw service worker registration failed.", error);
    expect(logger.info).not.toHaveBeenCalled();
  });

  it("works when session storage is blocked", () => {
    const logger = { info: vi.fn(), warn: vi.fn() };
    const blocked = {
      getItem: () => {
        throw new Error("blocked");
      },
      setItem: () => {
        throw new Error("blocked");
      },
    };
    reportServiceWorkerRegistrationError(refused(), logger, blocked);
    expect(logger.info).toHaveBeenCalledTimes(1);
    expect(logger.warn).not.toHaveBeenCalled();
  });
});
