// S2-263, S2-265: every settings write shows what the server did differently from what was asked, for example that a
// changed tool server was saved switched off (`notices` of config.set, config.apply and config.patch).
import { beforeEach, describe, expect, it, vi } from "vitest";

const toasts = vi.hoisted(() => [] as { severity?: string; message: unknown }[]);
vi.mock("../toast.ts", () => ({ showToast: (options: { message: unknown }) => toasts.push(options as never) }));

import { REDACTED_SENTINEL } from "../config-form-utils.ts";
import { configSecretFields } from "./config-secret-fields.ts";
import {
  CONFIG_FORM_AUTO_SAVE_DEBOUNCE_MS,
  createConfigCapabilityHarness,
  createDeferredSetServerMock,
} from "./config-test-harness.ts";

const savedOff = { code: "MCP_SAVED_OFF", servers: ["web"], message: "Saved switched off: web." };
const shown = [{ severity: "warning", message: savedOff.message }];

/** A server that answers every write with the notice. */
function noticeServer(config: Record<string, unknown>) {
  let hash = 1;
  let raw = JSON.stringify(config);
  return vi.fn(async (method: string, params?: unknown): Promise<unknown> => {
    if (method === "config.get") {
      return { config: JSON.parse(raw), parsed: JSON.parse(raw), raw, hash: `hash-${hash}`, valid: true, issues: [] };
    }
    if (method === "config.patch" || method === "config.set" || method === "config.apply") {
      const sent = JSON.parse((params as { raw: string }).raw) as Record<string, unknown>;
      raw = JSON.stringify(method === "config.patch" ? { ...JSON.parse(raw), ...sent } : sent);
      hash += 1;
      return { config: JSON.parse(raw), hash: `hash-${hash}`, notices: [savedOff] };
    }
    return {};
  });
}

const written = (request: { mock: { calls: unknown[][] } }) =>
  request.mock.calls.map(([method]) => method).filter((m) => /^config\.(?:set|apply|patch)$/u.test(String(m)));

async function loaded(config: Record<string, unknown>) {
  const request = noticeServer(config);
  const harness = createConfigCapabilityHarness(request);
  await harness.runtimeConfig.ensureLoaded();
  return { request, ...harness };
}

beforeEach(() => {
  toasts.length = 0;
});

describe("the notices of a settings write", () => {
  it.each(["save", "apply"] as const)("are shown after %s", async (action) => {
    const { request, runtimeConfig } = await loaded({ count: 1 });
    runtimeConfig.patchForm(["count"], 2);
    expect(await runtimeConfig[action]()).toBe(true);
    expect(written(request)).toEqual([action === "save" ? "config.set" : "config.apply"]);
    expect(toasts).toEqual(shown);
    runtimeConfig.dispose();
  });

  it("are shown after config.patch", async () => {
    const { request, runtimeConfig } = await loaded({ count: 1 });
    expect(await runtimeConfig.patch({ raw: { count: 2 }, note: "test" })).toBe(true);
    expect(written(request)).toEqual(["config.patch"]);
    expect(toasts).toEqual(shown);
    runtimeConfig.dispose();
  });

  it("are shown after a secret field was saved, such as a header of a tool server", async () => {
    vi.stubGlobal("window", new EventTarget());
    const path = ["mcp", "servers", "web", "headers", "X-Mode"];
    const { client, request, runtimeConfig } = await loaded({
      mcp: { servers: { web: { url: "https://web.example.test/mcp", headers: { "X-Mode": REDACTED_SENTINEL } } } },
    });
    const location = { pathname: "/settings", search: "" };
    const fields = configSecretFields({
      runtimeConfig,
      gateway: { snapshot: { client, phase: "connected" } },
      router: { getState: () => ({ location, matches: [] }), subscribe: () => () => undefined },
      navigate: () => undefined,
    } as never);
    expect(await fields.save(path, "typed-value")).toEqual({ ok: true });
    expect(written(request)).toEqual(["config.patch"]);
    expect(toasts).toEqual(shown);
    runtimeConfig.dispose();
  });

  it("are shown for the last change, sent while the window's settings are closed", async () => {
    vi.useFakeTimers();
    const server = createDeferredSetServerMock();
    let writes = 0;
    const request = vi.fn(async (method: string, params?: unknown) => {
      const answer = await server.request(method, params);
      writes += method === "config.set" ? 1 : 0;
      return method === "config.set" && writes === 2 ? { ...(answer as object), notices: [savedOff] } : answer;
    });
    const { runtimeConfig } = createConfigCapabilityHarness(request);
    await runtimeConfig.ensureLoaded();
    runtimeConfig.patchForm(["count"], 2);
    await vi.advanceTimersByTimeAsync(CONFIG_FORM_AUTO_SAVE_DEBOUNCE_MS);
    runtimeConfig.patchForm(["count"], 3);
    runtimeConfig.dispose();
    expect(server.submissions).toHaveLength(1);
    server.firstSet.resolve(undefined);
    await vi.advanceTimersByTimeAsync(0);
    expect(server.submissions).toHaveLength(2);
    expect(toasts).toEqual(shown);
  });

  it("are not shown when there are none", async () => {
    const { request, runtimeConfig } = await loaded({ count: 1 });
    request.mockImplementationOnce(async () => ({ config: { count: 2 }, hash: "hash-2" }));
    expect(await runtimeConfig.patch({ raw: { count: 2 }, note: "test" })).toBe(true);
    expect(toasts).toEqual([]);
    runtimeConfig.dispose();
  });
});
