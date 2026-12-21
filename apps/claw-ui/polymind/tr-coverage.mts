// POLYMIND: reports Turkish (or any locale) translation coverage vs the English source catalog.
// Usage (in apps/claw-ui): pnpm exec tsx polymind/tr-coverage.mts [locale] [--list]
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadControlUiSourceCatalog } from "../scripts/lib/control-ui-i18n-catalog.ts";
import {
  loadControlUiTranslationMemory,
  materializeControlUiLocaleCatalog,
} from "../scripts/lib/control-ui-i18n-catalog-values.ts";
import { flattenTranslations } from "../scripts/lib/control-ui-i18n-sync-plan.ts";

const here = path.dirname(fileURLToPath(import.meta.url));
const locale = process.argv[2] && !process.argv[2].startsWith("--") ? process.argv[2] : "tr";
const source = flattenTranslations(loadControlUiSourceCatalog());
const memory = loadControlUiTranslationMemory(
  path.join(here, "../ui/src/i18n/.i18n", `${locale}.tm.jsonl`),
);
const translated = flattenTranslations(materializeControlUiLocaleCatalog(source, memory));
const missing = [...source.keys()].filter((key) => !translated.has(key));
console.log(`${locale}: ${translated.size}/${source.size} keys translated, ${missing.length} missing`);
if (process.argv.includes("--list")) {
  for (const key of missing) console.log(JSON.stringify([key, source.get(key)]));
}
