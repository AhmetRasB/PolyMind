// POLYMIND: the one-line summary of an approval request (`commandText` / `title`) comes from the tool on the server, in
// English ("Run: ls", "Edit src/main.rs", "Fetch https://..."). The Turkish UI shows it in Turkish: the verb part is
// translated, the argument (command, path, URL, query) is kept as it is. Unknown summaries are shown unchanged.
import { getLocale } from "../../lib/reactive/i18n.ts";

type Rule = readonly [RegExp, (m: RegExpExecArray) => string];

// Order matters: the more specific forms come before the general ones ("Read output of" before "Read").
const TR_RULES: readonly Rule[] = [
  [/^Run: ([\s\S]*)$/, (m) => `Çalıştır: ${m[1]}`],
  [/^Run (\d+) sub-agents in parallel$/, (m) => `${m[1]} alt ajanı paralel çalıştır`],
  [/^Read output of ([\s\S]+)$/, (m) => `Çıktıyı oku: ${m[1]}`],
  [/^Read ([\s\S]+) of skill ([\s\S]*)$/, (m) => `Beceri dosyasını oku: ${m[2]} / ${m[1]}`],
  [/^Read ([\s\S]+)$/, (m) => `Oku: ${m[1]}`],
  [/^Write ([\s\S]+)$/, (m) => `Yaz: ${m[1]}`],
  [/^Edit ([\s\S]+)$/, (m) => `Düzenle: ${m[1]}`],
  [/^List ([\s\S]+)$/, (m) => `Listele: ${m[1]}`],
  [/^Glob ([\s\S]+)$/, (m) => `Dosya ara (glob): ${m[1]}`],
  [/^Grep ([\s\S]+)$/, (m) => `İçerikte ara (grep): ${m[1]}`],
  [/^Fetch ([\s\S]+)$/, (m) => `Getir: ${m[1]}`],
  [/^Search knowledge: ([\s\S]*)$/, (m) => `Bilgi tabanında ara: ${m[1]}`],
  [/^Search: ([\s\S]*)$/, (m) => `Web'de ara: ${m[1]}`],
  [/^Open ([\s\S]+) in browser$/, (m) => `Tarayıcıda aç: ${m[1]}`],
  [/^Kill ([\s\S]+)$/, (m) => `Durdur: ${m[1]}`],
  [/^Update todo list \((\d+) items\)$/, (m) => `Yapılacaklar listesini güncelle (${m[1]} öğe)`],
  [/^Take a screenshot of the primary screen$/, () => "Ana ekranın ekran görüntüsünü al"],
  [
    /^Ask ([\s\S]+) \(sends a digest of this conversation to that provider\)$/,
    (m) => `Sor: ${m[1]} (bu konuşmanın özeti o sağlayıcıya gönderilir)`,
  ],
  [/^Ask ([\s\S]+)$/, (m) => `Sor: ${m[1]}`],
  [/^Spawn sub-agent: ([\s\S]*)$/, (m) => `Alt ajan başlat: ${m[1]}`],
  [/^Council: ([\s\S]*)$/, (m) => `Konsey: ${m[1]}`],
  [/^Load skill ([\s\S]*)$/, (m) => `Beceriyi yükle: ${m[1]}`],
  [/^Switch to ([\s\S]+) mode$/, (m) => `Kipe geç: ${m[1]}`],
  [/^Remember: ([\s\S]*)$/, (m) => `Hatırla: ${m[1]}`],
  [/^Forget memory ([\s\S]+)$/, (m) => `Anıyı unut: ${m[1]}`],
  [/^Recall recent memories$/, () => "Son anıları getir"],
  [/^Recall ([\s\S]+)$/, (m) => `Anılarda ara: ${m[1]}`],
  [/^Recover original output ([\s\S]+)$/, (m) => `Özgün çıktıyı geri getir: ${m[1]}`],
  [/^Create ([^"]+?) "([\s\S]*)" in ([\s\S]+)$/, (m) => `Oluştur: ${m[1]} "${m[2]}" (${m[3]} içinde)`],
  [/^Create ([^"]+?) in ([\s\S]+)$/, (m) => `Oluştur: ${m[1]} (${m[2]} içinde)`],
];

/** `text` in Turkish for the known summary forms. */
export function approvalSummaryTr(text: string): string {
  for (const [re, to] of TR_RULES) {
    const m = re.exec(text);
    if (m) {
      return to(m);
    }
  }
  return text;
}

/** The approval summary in the UI language (English summaries pass through unchanged). */
export function localizeApprovalSummary(text: string): string {
  return getLocale() === "tr" ? approvalSummaryTr(text) : text;
}
