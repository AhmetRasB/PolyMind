// S2-19 / S2-20 (Local models): a dropped connection keeps the page mounted with a Reconnecting line, and the
// messages of the page stay in view (sticky) however far it is scrolled.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";

const page = readFileSync(new URL("./local-page.tsx", import.meta.url), "utf8");
const css = readFileSync(new URL("./local.css", import.meta.url), "utf8");
const strings = readFileSync(new URL("./strings.ts", import.meta.url), "utf8");

describe("Local models page on a dropped connection", () => {
  it("stays mounted once shown and says it is reconnecting", () => {
    expect(page).toMatch(/<Show\s+when=\{shown\(\)\}/);
    expect(page).not.toMatch(/<Show\s+when=\{advertised\(METHOD\.recommend\)\}/);
    expect(page).toMatch(/<Show when=\{!connected\(\)\}>\s*<p class="pm-local-reconnecting" role="status"/);
  });

  it("keeps the reconnect line, notices and the load error in a sticky block", () => {
    const block = page.slice(page.indexOf('<div class="pm-local-alerts">'), page.indexOf("</div>", page.indexOf("loadError()}")));
    expect(block).toContain("reconnectingInline");
    expect(block).toContain("notice()");
    expect(block).toContain("loadError()");
    expect(css).toMatch(/\.pm-local-alerts \{\s*position: sticky;/);
  });

  it("has the Reconnecting text in English and Turkish", () => {
    expect(strings).toMatch(/reconnectingInline: \["Reconnecting to Polymind… [^"]+", "Polymind'e yeniden bağlanılıyor… [^"]+"\]/);
  });
});
