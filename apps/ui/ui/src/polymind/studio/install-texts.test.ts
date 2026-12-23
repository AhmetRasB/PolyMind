import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value, t: (k: string) => k }));

import { installTexts, ps } from "./i18n.ts";

const panel = readFileSync(new URL("./mcp-panel.tsx", import.meta.url), "utf8");

afterEach(() => {
  locale.value = "en";
});

describe("the install review of a catalog server", () => {
  const stdio = { transport: "stdio", runsProgram: true, enabled: true };
  const http = { transport: "http", runsProgram: false, enabled: true };
  const button = (p: Parameters<typeof installTexts>[0]) => ps(installTexts(p).button);

  it("says start, connect or only install, by what installing does", () => {
    expect([stdio, http, { ...stdio, enabled: false }, { ...http, enabled: false }].map(button)).toEqual([
      "Install and start",
      "Install and connect",
      "Install",
      "Install",
    ]);
    locale.value = "tr";
    expect([stdio, http, { ...stdio, enabled: false }].map(button)).toEqual(["Kur ve başlat", "Kur ve bağlan", "Kur"]);
  });

  it("does not say above the button that a switched-off server is started or connected to", () => {
    expect(installTexts(stdio).lead).toBe("mcp.installLead");
    expect(installTexts(http).lead).toBe("mcp.installLeadRemote");
    for (const p of [stdio, http]) {
      expect(ps(installTexts({ ...p, enabled: false }).lead)).toContain("switched off");
    }
    locale.value = "tr";
    expect(ps(installTexts({ ...stdio, enabled: false }).lead)).toContain("kapalı olarak kaydedecek");
  });

  it("counts an SSE server as a start, and a server that does not say `enabled` as on", () => {
    expect(button({ transport: "sse", runsProgram: true, enabled: true })).toBe("Install and start");
    expect(button({ transport: "stdio" })).toBe("Install and start");
    expect(button({ transport: "http" })).toBe("Install and connect");
  });

  it("is what the dialog shows", () => {
    const dialog = panel.slice(panel.indexOf("function InstallDialog("), panel.indexOf("function ImportDialog("));
    expect(dialog).toContain("const texts = () => installTexts(preview() ?? e());");
    expect(dialog).toContain("{ps(texts().button)}");
    expect(dialog).toContain("ps(texts().lead)");
    expect(panel).not.toContain('ps("mcp.confirmInstall")');
  });
});

describe("the badge in the import list (S2-272)", () => {
  it("speaks of what the import will do, not of something done", () => {
    expect(panel).toContain('<Badge>{ps("mcp.disabledImport")}</Badge>');
    expect(ps("mcp.disabledImport")).toBe("Will be imported switched off");
    locale.value = "tr";
    expect(ps("mcp.disabledImport")).toBe("Kapalı olarak içe aktarılacak");
  });
});
