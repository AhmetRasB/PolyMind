// POLYMIND: one case folding for UI search boxes (S2-15). Plain toLowerCase turns "İ" into "i" plus a combining
// dot and leaves "I" as "i", so "istanbul" did not find "İstanbul" and "İNCELER" did not find "inceler". Both
// sides of a match must be folded with this.

/** Text folded for a case-insensitive search that also matches Turkish capitals and dotless i. */
export function foldSearchText(value: unknown): string {
  if (typeof value !== "string") {
    return "";
  }
  return value
    .trim()
    .toLocaleLowerCase("tr")
    .replace(/ı/gu, "i")
    .normalize("NFKD")
    .replace(/\u0307/gu, "")
    .normalize("NFC");
}

/** Does `text` contain `query`, both folded? An empty query matches everything. */
export function searchTextIncludes(text: unknown, query: unknown): boolean {
  return foldSearchText(text).includes(foldSearchText(query));
}
