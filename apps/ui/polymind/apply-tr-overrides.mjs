// POLYMIND: merges polymind/tr-overrides.json into ui/src/i18n/.i18n/tr.tm.jsonl (replace by key, else append).
// Row format (upstream): [segment_id, source text, translation, updated_at, ...aliases].
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const overrides = JSON.parse(fs.readFileSync(path.join(here, "tr-overrides.json"), "utf8"));
const file = path.join(here, "../ui/src/i18n/.i18n", `${overrides.locale}.tm.jsonl`);
const lines = fs.readFileSync(file, "utf8").split("\n");
const stamp = new Date().toISOString();
const index = new Map();
lines.forEach((line, i) => {
  if (line.startsWith("[")) index.set(JSON.parse(line)[0], i);
});
let replaced = 0;
let appended = 0;
for (const [key, text, translated] of overrides.rows) {
  if (index.has(key)) {
    // Keep the row's aliases (columns 5+): other keys with the same English text share this translation.
    const previous = JSON.parse(lines[index.get(key)]);
    if (previous[1] === text && previous[2] === translated) continue;
    lines[index.get(key)] = JSON.stringify([key, text, translated, stamp, ...previous.slice(4)]);
    replaced += 1;
  } else {
    const row = JSON.stringify([key, text, translated, stamp]);
    while (lines.length && lines[lines.length - 1] === "") lines.pop();
    lines.push(row);
    index.set(key, lines.length - 1);
    appended += 1;
  }
}
let fixed = 0;
for (let i = 0; i < lines.length; i++) {
  if (!lines[i].startsWith("[")) continue;
  const row = JSON.parse(lines[i]);
  let text = row[2];
  for (const [from, to] of overrides.replacements ?? []) text = text.split(from).join(to);
  if (text !== row[2]) {
    row[2] = text;
    lines[i] = JSON.stringify(row);
    fixed += 1;
  }
}
console.log(`tr replacements: ${fixed} rows fixed`);
fs.writeFileSync(file, lines.join("\n").replace(/\n*$/, "\n"));
console.log(`tr overrides: ${replaced} replaced, ${appended} appended`);
