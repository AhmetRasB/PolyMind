// POLYMIND: session titles are generated from the first reply and can carry raw markdown.
// Strip it for display only (the stored title is untouched).

export function plainTitle(title: string | null | undefined): string {
  if (!title) {
    return "";
  }
  return title
    .replace(/```[a-z0-9_-]*\n?/giu, "")
    .replace(/`([^`]*)`/gu, "$1")
    .replace(/`/gu, "")
    .replace(/!\[([^\]]*)\]\([^)]*\)/gu, "$1")
    .replace(/\[([^\]]*)\]\([^)]*\)/gu, "$1")
    .replace(/(\*\*|__)(.+?)\1/gu, "$2")
    .replace(/(^|[\s(])[*_]([^*_\s][^*_]*?)[*_](?=$|[\s).,;:!?])/gu, "$1$2")
    .replace(/^\s{0,3}(#{1,6}|[-*>]|\d+\.)\s+/u, "")
    .replace(/\s+/gu, " ")
    .trim();
}

/**
 * Model refs are `<provider>/<model id>`. Some catalogs name their own models `<provider>/<name>`, which gives
 * `nvidia/nvidia/nemotron-...`. Show the doubled prefix once. Display only: the real ref is passed on untouched.
 */
export function displayModelRef(ref: string): string {
  return ref.replace(/^([^/]+)\/\1\//u, "$1/");
}
