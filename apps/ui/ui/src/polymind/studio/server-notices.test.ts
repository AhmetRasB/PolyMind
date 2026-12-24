// S2-285: what a call to a tool server answers in `notices` is shown, on the Studio page and on the plugin page.
import { readFileSync } from "node:fs";
import { createRoot } from "solid-js";
import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  answer: {} as unknown,
  toasts: [] as { severity?: string; message: unknown }[],
  app: null as unknown,
}));
vi.mock("../../lib/toast.ts", () => ({ showToast: (o: { message: unknown }) => h.toasts.push(o) }));
vi.mock("../../lib/reactive/context.ts", () => ({ useApplication: () => h.app }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => "en", t: (k: string) => k }));

import { mcpImport, bindApp, uninstallPlugin } from "../skills/store.ts";
import { useStudioGateway } from "./api.ts";

const request = vi.fn(async (_method: string, _params: unknown) => h.answer);
const app = {
  gateway: {
    snapshot: { phase: "connected", client: { request } },
    subscribe: () => () => {},
    subscribeEvents: () => () => {},
  },
};
const cleared = { code: "MCP_APPROVALS_CLEARED", servers: ["a"], message: "Tool approvals were not kept: a." };

beforeEach(() => {
  h.toasts.length = 0;
  h.app = app;
  request.mockClear();
});

describe("notices of tool server changes", () => {
  const studio = () => createRoot(() => useStudioGateway());

  it("shows them for every change on the Studio page, and still answers", async () => {
    const gw = studio();
    h.answer = { ok: true, notices: [cleared] };
    for (const method of ["polymind.mcp.update", "polymind.mcp.delete", "polymind.mcp.install", "polymind.mcp.import"]) {
      h.toasts.length = 0;
      expect(await gw.call(method, { name: "a" })).toBe(h.answer);
      expect(h.toasts, method).toEqual([{ severity: "warning", message: cleared.message }]);
    }
  });

  it("shows them for a plugin's import and removal", async () => {
    bindApp(app as never);
    h.answer = { ok: true, servers: [], errors: [], mcpServersLeft: [], notices: [cleared] };
    await mcpImport("p", ["a"], []);
    await uninstallPlugin("p", true);
    expect(request.mock.calls.map(([method]) => method)).toEqual(["polymind.skills.mcpImport", "polymind.skills.uninstall"]);
    expect(h.toasts.map((t) => t.message)).toEqual([cleared.message, cleared.message]);
  });

  it("shows nothing without a notice, or for one without a text", async () => {
    const gw = studio();
    for (const answer of [{ ok: true }, null, { notices: [] }, { notices: "x" }, { notices: [null, { code: "X" }, { message: " " }] }]) {
      h.answer = answer;
      expect(await gw.call("polymind.mcp.delete")).toBe(answer);
    }
    expect(h.toasts).toEqual([]);
  });

  it("is the way the pages call the server", () => {
    const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
    for (const page of ["./mcp-panel.tsx", "./mcp-edit-dialog.tsx", "../skills/packs-page.tsx"]) {
      expect(read(page), page).not.toMatch(/client\??\.request/u);
    }
  });
});
