// S2-305: the screen over a saved chat when too many windows are open, and the switch from the offline state of a page
// to the page itself.
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { tooManyConnectionsFailure } from "../api/gateway-connect-errors.ts";
import { openBrowserModules } from "../pages/chat/browser-modules.test-support.ts";

type Support = typeof import("./shell-state.test-support.ts");
let modules: Awaited<ReturnType<typeof openBrowserModules>>;
let support: Support;

beforeAll(async () => {
  modules = await openBrowserModules();
  support = await modules.load<Support>("/src/app/shell-state.test-support.ts");
}, 120_000);
afterAll(() => modules.close());
afterEach(() => vi.unstubAllGlobals());

describe("a window that opened a saved chat", () => {
  const refused = { phase: "connecting" as const, ...tooManyConnectionsFailure() };

  it("shows the connection screen over the chat when no further window is taken", () => {
    const view = support.readSavedChatShell(refused);
    expect(view).toMatchObject({ initialGatewayConnection: true, tooManyConnections: true });
    // the header does not name the chat behind the screen
    expect(view.pageTitle).toBeTruthy();
    expect(view.pageTitle).not.toBe(support.readSavedChatShell({ phase: "connecting" }).pageTitle);
  });

  it("keeps the chat on screen during an ordinary connection attempt and once connected", () => {
    expect(support.readSavedChatShell({ phase: "connecting" })).toMatchObject({
      initialGatewayConnection: false,
      tooManyConnections: false,
    });
    expect(support.readSavedChatShell({ ...refused, phase: "connected" }).initialGatewayConnection).toBe(false);
  });
});

describe("a page that was opened while the server could not be reached", () => {
  it.each([
    ["en", "Waiting for the app to be reachable"],
    ["tr", "uygulamaya yeniden ulaşılması bekleniyor"],
  ])("shows the offline state in %s and then the page, without a reload", async (locale, offline) => {
    const reachable = Promise.withResolvers<unknown>();
    vi.stubGlobal("fetch", vi.fn(() => reachable.promise));
    const render = vi.fn(() => document.createTextNode("the real page"));
    const load = vi
      .fn(async () => ({ renderSolid: render }))
      .mockRejectedValueOnce(new TypeError("Failed to fetch dynamically imported module: /assets/page.js"));
    const view = await support.openRoute(locale, load);
    expect(view.container.textContent).toContain(offline);
    expect(render).not.toHaveBeenCalled();
    reachable.resolve(new Response("<!doctype html><html></html>", { headers: { "content-type": "text/html" } }));
    await vi.waitFor(() => {
      view.flush();
      expect(view.container.textContent).toBe("the real page");
    }, 20_000);
    expect(load).toHaveBeenCalledTimes(2);
    view.unmount();
  }, 60_000);
});
