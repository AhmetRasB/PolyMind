// POLYMIND: the few Code view texts the main bundle needs (navigation title, Files panel button). The rest of the
// strings live in i18n.ts, which is only loaded with the lazy page.
import { getLocale } from "../../lib/reactive/i18n.ts";

const text = {
  en: {
    title: "Code",
    subtitle: "Review what the agent wrote, edit files by hand, search the project and run a terminal.",
    open: "Open in Code view",
  },
  tr: {
    title: "Kod",
    subtitle: "Ajanın yazdıklarını incele, dosyaları elle düzenle, projede ara ve terminal çalıştır.",
    open: "Kod görünümünde aç",
  },
} as const;

export function ideNavText(key: "title" | "subtitle" | "open"): string {
  return (getLocale() === "tr" ? text.tr : text.en)[key];
}
