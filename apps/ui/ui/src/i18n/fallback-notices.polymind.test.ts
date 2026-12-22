// S1-37: model fallback and restore notices exist in Turkish with no English words, and every model-switch notice
// uses the same arrow.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const here = dirname(fileURLToPath(import.meta.url));
const rows = new Map(
  readFileSync(join(here, ".i18n/tr.tm.jsonl"), "utf8")
    .split("\n")
    .filter((line) => line.startsWith("["))
    .map((line) => JSON.parse(line) as string[])
    .map((row) => [row[0], row] as const),
);
const englishSource = readFileSync(join(here, "locales/en-chat-composer.ts"), "utf8");

const SWITCH_KEYS = [
  "chat.composer.modelFallbackEvent",
  "chat.composer.modelRestoredEvent",
  "chat.systemNotice.contextHandoff",
];
const ENGLISH_WORDS = /\b(?:fallback|router|returned|selected|model fallback|handoff)\b/iu;

describe("model fallback notices", () => {
  it("have Turkish text with no English words", () => {
    for (const key of ["chat.composer.modelFallbackEvent", "chat.composer.modelRestoredEvent"]) {
      const row = rows.get(key);
      expect(row?.[2], key).toBeTruthy();
      expect(row?.[2], key).not.toMatch(ENGLISH_WORDS);
      // the Turkish row translates the current English text, not an older one
      expect(englishSource, key).toContain(JSON.stringify(row?.[1]));
    }
  });

  it("all use the same arrow between the two models, in English and Turkish", () => {
    for (const key of SWITCH_KEYS) {
      const row = rows.get(key);
      for (const text of [row?.[1], row?.[2]]) {
        expect(text, key).toContain("{from} → {to}");
        expect(text, key).not.toMatch(/->|=>|⇒|➜|➔/u);
      }
    }
  });
});
