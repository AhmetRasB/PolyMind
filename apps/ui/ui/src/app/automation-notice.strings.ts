// POLYMIND: text of the automation toast (EN + TR), which follows the UI locale.
import { getLocale } from "../lib/reactive/i18n.ts";

export function automationFailedTitle(name: string): string {
  return getLocale() === "tr" ? `Otomasyon başarısız oldu: ${name}` : `Automation failed: ${name}`;
}
