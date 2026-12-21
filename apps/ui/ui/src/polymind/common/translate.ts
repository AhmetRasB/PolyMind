// POLYMIND: tiny EN + TR string tables for the dashboard / systems / secrets / worktrees / templates pages. `makeTranslator`
// follows the UI locale reactively (read inside JSX) and falls back to English for locales other than Turkish.
import { getLocale } from "../../lib/reactive/i18n.ts";

export type Entry = readonly [en: string, tr: string];

export function fill(text: string, params?: Record<string, string | number>): string {
  return params ? text.replace(/\{(\w+)\}/g, (_, k: string) => String(params[k] ?? `{${k}}`)) : text;
}

export function makeTranslator<K extends string>(table: Record<K, Entry>) {
  return (key: K, params?: Record<string, string | number>): string => {
    const entry: Entry = table[key];
    return fill(getLocale() === "tr" ? entry[1] : entry[0], params);
  };
}
