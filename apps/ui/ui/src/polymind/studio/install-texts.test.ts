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

  it("does not say that a switched-off server runs or connects now", () => {
    const labels = (p: Parameters<typeof installTexts>[0]) => [ps(installTexts(p).run), ps(installTexts(p).connect)];
    const off = { ...stdio, enabled: false };
    expect(labels(stdio)).toEqual(["This command will run", "Polymind will connect to"]);
    expect(labels({ transport: "http" })).toEqual(labels(stdio));
    expect(labels(off)).toEqual(["This command runs when you switch it on", "Polymind connects to this address when you switch it on"]);
    locale.value = "tr";
    expect(labels(off)).toEqual(["Bu komut, siz açtığınızda çalışır", "Polymind bu adrese, siz açtığınızda bağlanır"]);
    expect(panel).toContain("<ReviewTarget of={p()} runLabel={ps(texts().run)} connectLabel={ps(texts().connect)} />");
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

describe("a second list of servers in the paste (S2-272)", () => {
  it("is named in both languages, above the servers and when none can be imported", () => {
    const list = { ignored: "servers", read: "mcpServers" };
    expect(ps("mcp.importListIgnored", list)).toBe("The servers in “servers” are not imported: the JSON also has “mcpServers”, and only that list is read.");
    locale.value = "tr";
    expect(ps("mcp.importListIgnored", list)).toBe("“servers” içindeki sunucular içe aktarılmaz: JSON'da “mcpServers” da var ve yalnızca o liste okunur.");
    expect(panel).toContain('{ps("mcp.importListIgnored", list)}');
    expect(panel.match(/<ImportListsIgnored of=\{parsed\(\)\} \/>/gu)).toHaveLength(2);
  });
});

describe("the edit review of a server with approvals (S2-286)", () => {
  it("names every kind of approval that is cleared", () => {
    for (const part of ["auto-approve for all tools", "“Always allow” in chats", "global list of approved tools"]) {
      expect(ps("mcp.edit.clearsAuto")).toContain(part);
    }
    locale.value = "tr";
    for (const part of ["tüm araçlarındaki otomatik onay", "sohbetlerdeki “Her zaman izin ver”", "onaylı araçların genel listesindeki"]) {
      expect(ps("mcp.edit.clearsAuto")).toContain(part);
    }
  });
});
