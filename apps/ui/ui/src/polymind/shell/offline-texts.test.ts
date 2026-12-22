// S2-134: while the gateway is disconnected, these pages say "Connecting to Polymind…" instead of claiming the
// feature is "not available on this gateway".
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (file: string) => readFileSync(join(root, file), "utf8");

const PAGES = [
  { strings: "council/strings.ts", page: "council/council-page.tsx" },
  { strings: "secrets/strings.ts", page: "secrets/secrets-page.tsx" },
  { strings: "local/strings.ts", page: "local/local-page.tsx" },
  { strings: "setup/strings.ts", page: "setup/setup-page.tsx" },
  { strings: "channels/strings.ts", page: "channels/channels-page.tsx" },
  { strings: "talk/strings.ts", page: "talk/talk-page.tsx" },
];

describe("offline texts", () => {
  for (const { strings, page } of PAGES) {
    it(`${page} says it is connecting while offline`, () => {
      const row = /reconnecting: \["([^"]+)", "([^"]+)"\]/u.exec(read(strings));
      expect(row?.[1]).toMatch(/^Connecting to Polymind…/u);
      expect(row?.[2]).toMatch(/^Polymind'e bağlanılıyor…/u);
      expect(row?.[2]).not.toMatch(/ağ geçidinde kullanılamıyor/u);
      const source = read(page);
      expect(source).toMatch(/\(\s*"reconnecting"\s*\)|SS\.reconnecting/u);
      // every "unavailable" message is chosen only while connected
      for (const line of source.split(/\r?\n/u).filter((l) => /\(\s*"unavailable"\s*\)|SS\.unavailable\b/u.test(l))) {
        const nearby = source.slice(Math.max(0, source.indexOf(line) - 400), source.indexOf(line) + line.length);
        expect(nearby, line.trim()).toMatch(/connected\(\)/u);
      }
    });
  }
});
