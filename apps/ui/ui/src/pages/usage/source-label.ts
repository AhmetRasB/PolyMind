// POLYMIND: names of the sources that Polymind counts requests under (`UsageCtx.source`), as the Usage page shows them.
// Filters and exports keep the source itself: it is what the server matches.
import { getLocale } from "../../lib/reactive/i18n.ts";

const LABELS = new Map<string, readonly [en: string, tr: string]>([
  // summaries of meetings (feat_meetings.rs)
  ["meetings", ["Meetings", "Toplantılar"]],
]);

/** The name of a source in the UI language; a source without one is shown as it is. */
export function usageSourceLabel(source: string): string {
  const label = LABELS.get(source);
  return label ? label[getLocale() === "tr" ? 1 : 0] : source;
}

const NO_SESSION = "usage:unattributed:";

/** The server names requests without a session "No session (<source>)": the source in it gets its name. */
export function usageUnattributedName(key: string, name: string): string {
  const source = key.startsWith(NO_SESSION) ? key.slice(NO_SESSION.length) : "";
  return source ? name.replace(`(${source})`, () => `(${usageSourceLabel(source)})`) : name;
}
