// POLYMIND: the server keeps only the newest 300 resolved approvals (crates/pm-ui-server approvals.rs HISTORY_MAX).
// When the whole kept history is on screen, say so, so the cap is visible (S2-23).
export const APPROVAL_HISTORY_KEPT = 300;

/** The cap note's count, or null when more rows can still load or the history is below the cap. */
export function approvalHistoryCapNote(shown: number, hasMore: boolean): number | null {
  return !hasMore && shown >= APPROVAL_HISTORY_KEPT ? APPROVAL_HISTORY_KEPT : null;
}
