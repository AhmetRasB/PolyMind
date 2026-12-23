// POLYMIND: an inline approval card whose deadline has passed must not stay actionable. The card shows "expired" but
// only the sidebar row disabled its buttons; the chat passes the card as busy once it has expired. The server denies
// an expired request on its own.
import { createMemo } from "solid-js";
import { readVisibleTime } from "../../lib/reactive/visible-clock.ts";

export function isApprovalExpiredAt(approval: { expiresAtMs?: number } | null | undefined, nowMs: number): boolean {
  const at = approval?.expiresAtMs;
  return typeof at === "number" && Number.isFinite(at) && at > 0 && at <= nowMs;
}

/** Reactive: re-checks every second while the approval is still open. */
export function isApprovalExpired(approval: { expiresAtMs?: number } | null | undefined): boolean {
  const at = approval?.expiresAtMs;
  if (typeof at !== "number" || !Number.isFinite(at) || at <= 0) {
    return false;
  }
  const now = Date.now();
  if (at > now) {
    readVisibleTime(1_000); // track the clock until the deadline passes
    return false;
  }
  return true;
}

/**
 * `isApprovalExpired` as a value that changes once, at the deadline. The chat builds the props of the approval card in
 * one object: reading the clock there makes a new object every second, and the card then draws its diff again and
 * closes a "Show all" or "Raw diff" the user has just opened.
 */
export function createApprovalExpired(approval: () => { expiresAtMs?: number } | null | undefined): () => boolean {
  return createMemo(() => isApprovalExpired(approval()));
}
