// POLYMIND: change events the server sends after another window changed shared coding state (crates/pm-ui-server
// changes.rs), so an open panel re-reads instead of showing what was true before (S2-10).

/** Standing ("Always allow") grants were added or revoked. */
const GRANTS_CHANGED = "polymind.grants.changed";

/** True for an event after which the auto-approve panel must read its grants again. */
export function refreshesGrants(event: string): boolean {
  return event === GRANTS_CHANGED;
}
