// Local bilingual helper for hub pages (tr default, en toggle). Reads language from settings.
import { useEffect, useState } from "react";
import { api } from "@/lib/api";

export type Lang = "tr" | "en";
let current: Lang = "tr";
let loaded = false;
const subs = new Set<(l: Lang) => void>();

export function setHubLang(l: Lang) {
  current = l;
  subs.forEach((s) => s(l));
}

async function ensureLoaded() {
  if (loaded) return;
  loaded = true;
  try {
    const s = await api.getSettings();
    if (s?.language) setHubLang(s.language);
  } catch { /* ignore */ }
}

export function useLang(): Lang {
  const [l, setL] = useState<Lang>(current);
  useEffect(() => {
    subs.add(setL);
    ensureLoaded();
    setL(current);
    return () => { subs.delete(setL); };
  }, []);
  return l;
}

/** Returns a picker: tx("Merhaba", "Hello"). */
export function useTx() {
  const l = useLang();
  return (tr: string, en: string) => (l === "tr" ? tr : en);
}
