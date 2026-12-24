// The reviews of tool servers as the user sees them: import, install, edit, remove, and the plugin page (S2-263, S2-265,
// S2-275, S2-289, S2-302).
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { openBrowserModules } from "../../pages/chat/browser-modules.test-support.ts";

type Support = typeof import("./mcp-dialogs.test-support.ts");
let modules: Awaited<ReturnType<typeof openBrowserModules>>;
let support: Support;
let page: Awaited<ReturnType<Support["openToolsPanel"]>> | undefined;

beforeAll(async () => {
  modules = await openBrowserModules();
  support = await modules.load<Support>("/src/polymind/studio/mcp-dialogs.test-support.ts");
}, 120_000);
afterAll(() => modules.close());
afterEach(() => {
  vi.restoreAllMocks();
  page?.unmount();
  page = undefined;
});

// the first page in a language loads its texts, which takes a while on a slow machine
vi.setConfig({ testTimeout: 60_000 });

const ADDRESS = "https://tools.example.test/sse";
const BRIDGE = "npx -y bridge-that-does-not-exist https://tools.example.test/sse";
const stdio = {
  name: "files",
  transport: "stdio",
  runsProgram: true,
  commandLine: "no-such-program --dir /work",
  url: null as string | null,
  enabled: true,
  replaces: false,
  commandAvailable: true as boolean | null,
  envKeys: ["MODE"],
  headerKeys: [] as string[],
  env: [{ key: "MODE", value: "shown-value" }],
};
const off = { ...stdio, name: "resting", enabled: false, commandLine: "no-such-rest" };
const sse = { ...stdio, name: "events", transport: "sse", commandLine: BRIDGE, url: ADDRESS, envKeys: [], env: [] };
const http = {
  ...stdio,
  name: "web",
  transport: "http",
  runsProgram: false,
  commandLine: "https://web.example.test/mcp",
  commandAvailable: null,
  envKeys: [],
  headerKeys: ["X-Mode"],
  env: [{ key: "X-Mode", value: "shown-header" }],
};

describe("the import dialog", () => {
  const WORDS = {
    en: { open: "Import JSON", preview: "Preview" },
    tr: { open: "JSON içe aktar", preview: "Önizle" },
  };
  async function openImport(locale: "en" | "tr", servers: (typeof stdio)[]) {
    page = await support.openToolsPanel(locale, {
      "polymind.mcp.importPreview": { servers },
      "polymind.mcp.import": { servers, errors: [] },
    });
    await page.click(WORDS[locale].open);
    const mcpServers = Object.fromEntries(servers.map((s) => [s.name, { command: "no-such-program" }]));
    await page.type("textarea", JSON.stringify({ mcpServers }));
    await page.click(WORDS[locale].preview);
    return page;
  }
  const secretsNote = () => page!.all('[data-testid="mcp-import-secrets-note"]').map((e) => e.textContent);
  const review = () => page!.all('[data-testid="mcp-import-review"]')[0];

  it("reviews servers that are on, and sends the commands that were shown", async () => {
    const p = await openImport("en", [stdio]);
    expect(p.text()).toContain("One of these servers starts a program on this computer as soon as you import it.");
    await p.click("Review commands");
    expect(review()?.textContent).toContain("These commands will run on this computer");
    expect(review()?.textContent).toContain(stdio.commandLine);
    expect(review()?.textContent).toContain("MODE=shown-value");
    expect(p.sent.some((c) => c.method === "polymind.mcp.import")).toBe(false);
    await p.click("Run and import 1");
    expect(p.sent.find((c) => c.method === "polymind.mcp.import")?.params).toMatchObject({
      confirmed: true,
      names: ["files"],
      confirmedCommands: [stdio.commandLine],
    });
  });

  it("marks the ones that are off in a mixed import", async () => {
    const p = await openImport("en", [stdio, off]);
    expect(p.text()).toContain("Will be imported switched off");
    await p.click("Review commands");
    expect(review()?.textContent).toContain("Importing starts 1 of the 2 programs below");
    const items = p.all(".studio-import-item").map((e) => e.textContent ?? "");
    expect(items.map((t) => t.includes("Saved switched off"))).toEqual([false, true]);
    expect(p.button("Import 2, run 1")).toBeTruthy();
  });

  it("says that nothing starts when all are off", async () => {
    const p = await openImport("en", [off]);
    expect(p.text()).not.toContain("starts a program on this computer as soon as");
    await p.click("Review commands");
    expect(review()?.textContent).toContain("These commands are saved, not started");
    expect(review()?.textContent).not.toContain("will run on this computer");
    expect(p.button("Import 1")).toBeTruthy();
  });

  it("shows the command and the address of an SSE server", async () => {
    const p = await openImport("en", [sse]);
    await p.click("Review commands");
    expect(review()?.querySelector("pre")?.textContent).toBe(BRIDGE);
    expect(review()?.textContent).toContain(`Connects to ${ADDRESS}`);
  });

  it.each([
    ["en", "Passwords and keys are shown in full on this screen", "Import 1"],
    ["tr", "Parolalar ve anahtarlar bu ekranda tam gösterilir", "1 sunucuyu aktar"],
  ] as const)("says in %s that passwords are visible when only addresses are imported", async (locale, note, button) => {
    const p = await openImport(locale, [http]);
    expect(secretsNote()).toEqual([expect.stringContaining(note)]);
    expect(p.text()).toContain("X-Mode=shown-header");
    // no review step: this button imports
    await p.click(button);
    expect(p.sent.find((c) => c.method === "polymind.mcp.import")?.params).toMatchObject({ names: ["web"], confirmedCommands: [] });
  });
});

describe("the install review", () => {
  const entry = {
    id: "events",
    name: "Events",
    description: "Test entry",
    category: "dev",
    replaces: null,
    requiresKey: null,
    license: null,
    homepage: null,
    requires: [],
    tags: [],
    transport: "sse",
    runsProgram: true,
    params: [],
    installed: false,
  };
  async function openInstall(preview: object) {
    page = await support.openToolsPanel("en", {
      "polymind.mcp.catalog": { entries: [entry], categories: ["dev"] },
      "polymind.mcp.installPreview": { requires: [], ...preview },
      "polymind.mcp.install": { server: { name: "events" } },
    });
    await page.click("Marketplace");
    await page.click("Install");
    return page;
  }

  it("shows the command and the address of an SSE server, and installs what was shown", async () => {
    const p = await openInstall(sse);
    expect(p.all("pre").map((e) => e.textContent)).toEqual([BRIDGE, ADDRESS]);
    expect(p.text()).toContain("This command will run");
    expect(p.text()).toContain("Polymind will connect to");
    await p.click("Install and start");
    expect(p.sent.find((c) => c.method === "polymind.mcp.install")?.params).toMatchObject({
      catalogId: "events",
      confirmed: true,
      confirmedCommand: BRIDGE,
    });
  });

  it("does not say that a switched-off server runs", async () => {
    const p = await openInstall({ ...sse, enabled: false });
    expect(p.text()).toContain("This command runs when you switch it on");
    expect(p.text()).not.toContain("This command will run");
    expect(p.button("Install and start")).toBeUndefined();
  });
});

describe("an installed server", () => {
  const server = (enabled: boolean) => ({
    name: "events",
    enabled,
    state: enabled ? "running" : "disabled",
    transport: "stdio",
    commandLine: "no-such-program",
    url: null,
    envKeys: [],
    headerKeys: [],
    toolCount: 0,
    tools: [],
    resources: 0,
    prompts: 0,
    error: null,
    stderrTail: [],
    catalogId: null,
    edit: { command: "no-such-program", args: [], env: [] },
  });
  async function openServer(locale: string, enabled: boolean, preview: object = {}) {
    page = await support.openToolsPanel(locale, {
      "polymind.mcp.list": { servers: [server(enabled)] },
      "polymind.mcp.updatePreview": { ...sse, changed: true, clearsAutoApprove: false, enabled, restarts: enabled, ...preview },
    });
    page.all<HTMLButtonElement>(".mcp-server-row__summary")[0]!.click();
    await support.settle();
    return page;
  }

  it("shows the command and the address of an SSE server in the edit review", async () => {
    const p = await openServer("en", true);
    await p.click("Edit");
    await p.click("Review");
    const dialog = p.all(".studio-dialog")[0]!;
    expect([...dialog.querySelectorAll("pre")].map((e) => e.textContent)).toEqual([BRIDGE, ADDRESS]);
    expect(dialog.textContent).toContain("This server will run");
    expect(dialog.textContent).toContain("Polymind will connect to");
    expect(dialog.textContent).toContain("The server starts again");
  });

  it.each([
    ["en", "Remove", "Cancel", ["every approval given to them is removed too", "“Always allow” in chats", "their entries in the global list of approved tools"]],
    ["tr", "Kaldır", "Vazgeç", ["onlara verilen tüm onaylar da silinir", "sohbetlerdeki “Her zaman izin ver”", "onaylı araçların genel listesindeki kayıtları"]],
  ])("says in %s before a removal that the approvals go too", async (locale, remove, cancel, says) => {
    // the question is loaded on demand and waits for its element, which the small DOM does not define
    vi.spyOn(customElements, "get").mockReturnValue(HTMLElement);
    const p = await openServer(locale, true);
    await p.click(remove);
    await vi.waitFor(() => expect(p.text()).toContain(says[0]), 20_000);
    for (const part of says) {
      expect(p.text()).toContain(part);
    }
    // nothing is removed before the answer, or when it is no
    await p.click(cancel);
    expect(p.sent.some((c) => c.method === "polymind.mcp.delete")).toBe(false);
  });

  it.each([
    [
      "en",
      ["Edit", "Review"],
      ["This command runs when you switch it on", "Polymind connects to this address when you switch it on", "The server is not started."],
      ["This server will run", "Polymind will connect to"],
    ],
    [
      "tr",
      ["Düzenle", "İncele"],
      ["Bu komut, siz açtığınızda çalışır", "Polymind bu adrese, siz açtığınızda bağlanır", "Sunucu başlatılmaz."],
      ["Bu sunucu şunu çalıştıracak", "Polymind şuna bağlanacak"],
    ],
  ])("does not say in %s that a switched-off server will run", async (locale, buttons, says, saysNot) => {
    const p = await openServer(locale, false);
    for (const name of buttons) {
      await p.click(name);
    }
    const text = p.all(".studio-dialog")[0]!.textContent;
    for (const part of says) {
      expect(text).toContain(part);
    }
    for (const part of saysNot) {
      expect(text).not.toContain(part);
    }
  });
});

describe("the plugin page", () => {
  const plugin = {
    name: "pack",
    version: null,
    description: "",
    author: null,
    homepage: null,
    license: null,
    skills: 0,
    commands: 0,
    mcpServers: ["files", "events", "web"],
    mcpImported: [],
    hooksIgnored: [],
    enabled: true,
    source: "folder:/x",
    installedAt: 0,
  };
  const listed = (s: typeof stdio) => ({ ...s, keys: [...s.envKeys, ...s.headerKeys], exists: false, imported: false, problem: null });

  it.each([
    ["en", "MCP servers…", "Passwords and keys are shown in full", `Connects to ${ADDRESS}`, "Saved switched off", "Import 3, run 1"],
    ["tr", "MCP sunucuları…", "Parolalar ve anahtarlar bu ekranda tam gösterilir", `${ADDRESS} adresine bağlanır`, "Kapalı olarak kaydedilir", "3 sunucuyu aktar, 1 tanesini çalıştır"],
  ])("reviews the servers of a plugin in %s", async (locale, open, note, connects, savedOff, button) => {
    page = await support.openPluginPage(locale, {
      "polymind.skills.list": { skills: [], plugins: [plugin], marketplaces: [], userDir: null, pluginsDir: null, bundledDir: null },
      "polymind.skills.mcpPreview": { servers: [off, sse, http].map(listed) },
      "polymind.skills.mcpImport": { servers: [], errors: [] },
    });
    await page.click(open);
    const panel = page.all(".pm-skills-panel")[0]!;
    expect(panel.textContent).toContain(note);
    const rows = [...panel.querySelectorAll("label")].map((e) => e.textContent ?? "");
    expect(rows[0]).toContain(savedOff);
    expect(rows[1]).toContain(BRIDGE);
    expect(rows[1]).toContain(connects);
    expect(rows[1]).not.toContain(savedOff);
    expect(rows[2]).toContain("X-Mode=shown-header");
    // nothing is chosen for the user
    const boxes = [...panel.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
    expect(boxes).toHaveLength(3);
    expect(boxes.some((b) => b.checked)).toBe(false);
    for (const box of boxes) {
      box.checked = true;
      box.dispatchEvent(new Event("change", { bubbles: true }));
      await support.settle();
    }
    await page.click(button);
    expect(page.sent.find((c) => c.method === "polymind.skills.mcpImport")?.params).toEqual({
      plugin: "pack",
      names: ["resting", "events", "web"],
      confirmed: true,
      confirmedCommands: [off.commandLine, BRIDGE],
    });
  });
});
