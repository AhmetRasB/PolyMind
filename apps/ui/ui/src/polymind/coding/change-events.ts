// POLYMIND: change events the server sends after another window changed shared coding state (crates/pm-ui-server
// changes.rs), so an open panel re-reads instead of showing what was true before (S2-10).

/** Standing ("Always allow") grants were added or revoked. */
const GRANTS_CHANGED = "polymind.grants.changed";

/** True for an event after which the auto-approve panel must read its grants again. */
export function refreshesGrants(event: string): boolean {
  return event === GRANTS_CHANGED;
}

/** A chat template was saved, deleted or imported (in this window or another one). */
export const TEMPLATES_CHANGED = "polymind.templates.changed";
/** A memory was added, edited, removed or imported on a page, or memory was switched on or off (in any window). */
export const MEMORY_CHANGED = "polymind.memory.changed";
/** A worktree was created, removed or pruned (in this window or another one). */
export const WORKTREES_CHANGED = "polymind.worktrees.changed";
