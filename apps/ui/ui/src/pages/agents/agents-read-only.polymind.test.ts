// S2-202: the Agents page says why its controls are off and where the related settings are.
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { serverKeepsConfigPath } from "../../lib/config/server-config-keys.ts";
import { openBrowserModules } from "../chat/browser-modules.test-support.ts";

// a busy machine is slow, not wrong
vi.setConfig({ testTimeout: 60_000 });

type Support = typeof import("./agents-read-only.test-support.ts");
let modules: Awaited<ReturnType<typeof openBrowserModules>>;
let support: Support;
let view: Awaited<ReturnType<Support["openAgents"]>> | undefined;

beforeAll(async () => {
  modules = await openBrowserModules();
  support = await modules.load<Support>("/src/pages/agents/agents-read-only.test-support.ts");
}, 120_000);
afterAll(() => modules.close());
afterEach(() => {
  view?.unmount();
  view = undefined;
});

const note = () => view!.container.querySelector<HTMLElement>("[data-polymind-agent-read-only]");

describe("Agents page, read-only (S2-202)", () => {
  it("says so in English, next to the controls that are off, and links the pages to use", async () => {
    const open = vi.fn();
    view = await support.openAgents("en", "skills", true, open);
    expect(note()?.textContent).toContain("These settings are read-only here");
    expect(note()?.textContent).toContain("cannot be changed on this page");
    const links = [...note()!.querySelectorAll<HTMLElement>("a")];
    expect(links.map((a) => a.getAttribute("href"))).toEqual([
      "/app/settings/accounts",
      "/app/settings/roles",
      "/app/settings/skill-packs",
    ]);
    expect(links.every((a) => a.textContent && !a.textContent.includes("tabs."))).toBe(true);
    const button = (name: string) =>
      [...view!.container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === name);
    // the panel is loaded on demand
    await vi.waitFor(() => expect(button("Disable all")).toBeTruthy(), 20_000);
    expect(button("Disable all")!.hasAttribute("disabled") || button("Disable all")!.disabled).toBe(true);
    links[1]!.click();
    expect(open).toHaveBeenCalledWith("roles");
  });

  it("says so in Turkish", async () => {
    view = await support.openAgents("tr", "skills", true);
    expect(note()?.textContent).toContain("Bu ayarlar burada salt okunur");
    expect(note()?.textContent).toContain("bu sayfada değiştirilemez");
    expect(note()?.textContent).not.toContain("read-only");
  });

  it("is not shown where the page works, or when agents can be changed", async () => {
    view = await support.openAgents("en", "cron", true);
    expect(note()).toBeNull();
    // the Overview tab needs elements the small DOM of the tests does not have, so only the choice is checked
    expect(["overview", "tools", "skills", "files", "channels", "memory"].filter(support.isAgentProfilePanel)).toEqual([
      "overview",
      "tools",
      "skills",
    ]);
    view.unmount();
    view = await support.openAgents("en", "skills", false);
    expect(note()).toBeNull();
  });

  it("is on while the server keeps no agent profiles, also when it takes other settings", () => {
    const { page, context } = support.pageState();
    expect(serverKeepsConfigPath(["agents", "entries"])).toBe(false);
    expect(page.read().access).toMatchObject({ agentProfilesReadOnly: true, canUpdateConfig: false });
    page.read().onOpenRelatedSettings("accounts");
    expect(context.navigate).toHaveBeenCalledWith("accounts");
    page.dispose();
  });
});
