// POLYMIND: Turkish-aware case folding for every UI search box (S2-15). Plain toLowerCase turns "İ" into "i" plus a
// combining dot and leaves "I" as "i", so "istanbul" did not find "İstanbul" and "İNCELER" did not find "inceler".
// Folding "I", "İ", "ı" and "i" to one "i" makes both directions match. Callers that already lowercased the text
// with the default locale still match, because the stray combining dot after "i" is dropped too.
export function foldSearchCase(value: string): string {
  return value
    .toLocaleLowerCase("tr")
    .replace(/i\u0307/gu, "i")
    .replace(/ı/gu, "i")
    .replace(/ς/gu, "σ");
}
