// Human names for the agent's raw tool names, approval summaries and checkpoint labels ("edit_file", "Edit src/a.rs",
// "before edit_file"), in the UI language. Pure text helpers: no gateway, no state.
import { getLocale } from "../../lib/reactive/i18n.ts";

function isTr(): boolean {
  const l = String(getLocale() ?? "en").toLowerCase();
  return l === "tr" || l.startsWith("tr-");
}

type Names = Record<string, string>;

const TOOL_EN: Names = {
  edit_file: "Edit file",
  write_file: "Write file",
  read_file: "Read file",
  list_dir: "List folder",
  glob: "Find files",
  grep: "Search in files",
  bash: "Run command",
  web_fetch: "Fetch web page",
  web_search: "Web search",
};
const TOOL_TR: Names = {
  edit_file: "Dosya düzenleme",
  write_file: "Dosya yazma",
  read_file: "Dosya okuma",
  list_dir: "Klasör listeleme",
  glob: "Dosya bulma",
  grep: "Dosyalarda arama",
  bash: "Komut çalıştırma",
  web_fetch: "Web sayfası getirme",
  web_search: "Web araması",
};
const NOUN_EN: Names = { edit_file: "file edit", write_file: "file write", bash: "command", web_fetch: "web fetch" };
const NOUN_TR: Names = { edit_file: "Dosya düzenleme", write_file: "Dosya yazma", bash: "Komut", web_fetch: "Web getirme" };

/** "edit_file" -> "Edit file" / "Dosya düzenleme". Unknown names pass through. */
export function friendlyToolName(name: string | null | undefined): string {
  const n = (name ?? "").trim();
  if (!n) {
    return "";
  }
  return (isTr() ? TOOL_TR : TOOL_EN)[n] ?? n;
}

/** "before edit_file" -> "Before file edit" / "Dosya düzenleme öncesi". Other labels pass through. */
export function friendlyCheckpointLabel(label: string | null | undefined): string | null {
  const l = (label ?? "").trim();
  if (!l) {
    return null;
  }
  const m = /^before\s+(\S+)$/i.exec(l);
  if (!m) {
    return l;
  }
  const tool = m[1] ?? "";
  if (isTr()) {
    return `${NOUN_TR[tool] ?? TOOL_TR[tool] ?? tool} öncesi`;
  }
  return `Before ${NOUN_EN[tool] ?? (TOOL_EN[tool] ?? tool).toLowerCase()}`;
}

/** A checkpoint taken right before a tool call is not "after" any message. */
export function isBeforeToolCheckpoint(label: string | null | undefined): boolean {
  return /^before\s+\S+$/i.test((label ?? "").trim());
}

const SUMMARY_TR: [RegExp, string][] = [
  [/^Edit (.+)$/s, "Düzenle: $1"],
  [/^Write (.+)$/s, "Yaz: $1"],
  [/^Read (.+)$/s, "Oku: $1"],
  [/^List (.+)$/s, "Listele: $1"],
  [/^Glob (.+)$/s, "Dosya bul: $1"],
  [/^Grep (.+)$/s, "Ara: $1"],
  [/^Fetch (.+)$/s, "Getir: $1"],
  [/^Run: (.+)$/s, "Çalıştır: $1"],
];

/** The server's English one-line summary of a tool call ("Edit src/a.rs"), in the UI language. */
export function friendlySummary(summary: string): string {
  if (!isTr()) {
    return summary;
  }
  for (const [re, to] of SUMMARY_TR) {
    if (re.test(summary)) {
      return summary.replace(re, to);
    }
  }
  return summary;
}
