// POLYMIND: every tool server review says that passwords and keys are shown in full there (S2-244).
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");

describe("tool server reviews", () => {
  it("carry the note about visible passwords on the import, edit and plugin reviews", () => {
    for (const file of ["./mcp-panel.tsx", "./mcp-edit-dialog.tsx", "../skills/packs-page.tsx"]) {
      expect(read(file), file).toContain('data-testid="mcp-review-secrets-note"');
    }
  });

  it("have the note in English and Turkish", () => {
    const studio = read("./i18n.ts").match(/"mcp\.reviewShowsSecrets": "[^"]+"/gu) ?? [];
    expect(studio).toHaveLength(2);
    expect(studio[0]).toContain("shown in full");
    expect(studio[1]).toContain("tam gösterilir");
    const plugins = read("../skills/strings.ts").match(/mcpShowsSecrets: \["([^"]+)", "([^"]+)"\]/u);
    expect(plugins?.[1]).toContain("shown in full");
    expect(plugins?.[2]).toContain("tam gösterilir");
  });
});
