// POLYMIND: pure helpers for the setup wizard (no Solid, no i18n, so they are easy to test).

/** Keep the list order (not the click order) and drop ids that are no longer in the list. */
export function orderPicked(order: readonly string[], picked: readonly string[]): string[] {
  return order.filter((id) => picked.includes(id));
}

/** "Add more providers": the ones that already work are done, so they are not walked through again. */
export function pickedForMore(picked: readonly string[], outcomes: Readonly<Record<string, { state: string } | undefined>>): string[] {
  return picked.filter((id) => outcomes[id]?.state !== "ok");
}

/** The label of the key a save added, by comparing the labels before and after (null when it cannot be told). */
export function addedKeyLabel(before: readonly string[], after: readonly string[]): string | null {
  const added = after.filter((l) => !before.includes(l));
  return added.length === 1 ? added[0]! : null;
}

/** The app's landing places (home, a chat, a new session): the only places the first-run wizard may take over. */
export function isLandingPath(pathname: string): boolean {
  const path = pathname.replace(/\/+$/, "");
  return path === "" || path === "/" || path === "/chat" || path.startsWith("/chat/") || path === "/new" || path.startsWith("/new/");
}
