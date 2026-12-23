// POLYMIND: one case folding for UI search boxes (S2-15). Plain toLowerCase turns "İ" into "i" plus a combining
// dot and leaves "I" as "i", so "istanbul" did not find "İstanbul" and "İNCELER" did not find "inceler". Both
// sides of a match must be folded with this. The case part is the shared foldSearchCase, so every search box
// folds letters the same way.

import { foldSearchCase } from "../../../src/shared/search-case.ts";

/** Text folded for a case-insensitive search that also matches Turkish capitals and dotless i. */
export function foldSearchText(value: unknown): string {
  if (typeof value !== "string") {
    return "";
  }
  return foldSearchCase(value.trim())
    .normalize("NFKD")
    .replace(/\u0307/gu, "")
    .normalize("NFC");
}

/** Does `text` contain `query`, both folded? An empty query matches everything. */
export function searchTextIncludes(text: unknown, query: unknown): boolean {
  return foldSearchText(text).includes(foldSearchText(query));
}
