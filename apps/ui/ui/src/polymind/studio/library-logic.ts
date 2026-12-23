// POLYMIND: pure helpers of the Studio library panel (no Solid, no gateway).

/**
 * What an event of `polymind.knowledge.ingest` means for the open collection: another window deleted it (`close`), or
 * its documents changed (`reload`). `none`: it is about another collection, or none is open.
 */
export function openCollectionAction(payload: Record<string, unknown>, open: string | null): "close" | "reload" | "none" {
  if (!open || payload.collection !== open) {
    return "none";
  }
  return payload.state === "changed" && payload.reason === "deleted" ? "close" : "reload";
}

/** A project of `projects.list` for a picker: its name, else its id. */
export function projectChoice(p: { id: string; displayName?: string | null }): { id: string; name: string } {
  return { id: p.id, name: p.displayName?.trim() || p.id };
}
