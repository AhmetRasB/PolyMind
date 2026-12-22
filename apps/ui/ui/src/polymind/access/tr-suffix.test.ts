// POLYMIND: Turkish case endings after "Polymind" follow its last vowel (i): Polymind'in, 'i, 'e, 'de, 'den.
// This scans the source of the panel areas, so a new string with "Polymind'ın" or "Polymind'a" fails here.
import { readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const AREAS = [
  "access", "devices", "automation", "channels", "meetings", "memory", "secrets", "skills", "templates", "accounts",
  "studio", "talk", "local", "setup", "worktrees", "ide", "council", "systems",
];
const WRONG = /Polymind'(ın|ı|a|da|dan|ya|ta|tan)(?![A-Za-zçğıöşüÇĞİÖŞÜ])/u;

function sources(dir: string): string[] {
  const out: string[] = [];
  for (const name of readdirSync(dir)) {
    if (name === "node_modules") {
      continue;
    }
    const path = join(dir, name);
    if (statSync(path).isDirectory()) {
      out.push(...sources(path));
    } else if (/\.(ts|tsx)$/.test(name) && !/\.test\.tsx?$/.test(name)) {
      out.push(path);
    }
  }
  return out;
}

describe("Turkish suffixes after Polymind", () => {
  it("use the front-vowel endings in every panel area", () => {
    const bad: string[] = [];
    for (const area of AREAS) {
      for (const file of sources(join(ROOT, area))) {
        readFileSync(file, "utf8")
          .split(/\r?\n/)
          .forEach((line, i) => {
            const m = WRONG.exec(line);
            if (m) {
              bad.push(`${file.slice(ROOT.length + 1)}:${i + 1} ${m[0]}`);
            }
          });
      }
    }
    expect(bad).toEqual([]);
  });
});
