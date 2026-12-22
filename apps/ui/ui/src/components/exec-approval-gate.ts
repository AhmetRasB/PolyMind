// POLYMIND: when an approval may still be decided. An expired request is closed on the server (it denies it on its
// own), so neither its buttons nor its keyboard shortcuts may send a decision; the card says "expired" instead.
import { isApprovalExpiredAt } from "../pages/chat/approval-expiry.ts";

/** False once the approval's deadline has passed. */
export function approvalStillOpen(approval: { expiresAtMs?: number } | null | undefined, nowMs = Date.now()): boolean {
  return Boolean(approval) && !isApprovalExpiredAt(approval, nowMs);
}

/** Whether a keyboard shortcut on the approval dialog may decide the active request. */
export function approvalShortcutAllowed(
  input: {
    approval: { expiresAtMs?: number } | null | undefined;
    defaultPrevented: boolean;
    repeat: boolean;
    busy: boolean;
    deciding: boolean;
    connected: boolean;
    canDecide: boolean;
  },
  nowMs = Date.now(),
): boolean {
  return (
    approvalStillOpen(input.approval, nowMs) &&
    !input.defaultPrevented &&
    !input.repeat &&
    !input.busy &&
    !input.deciding &&
    input.connected &&
    input.canDecide
  );
}

/**
 * The server's own title of an exec request (an install from the Local models page: "Install Ollama"), shown instead
 * of "<agent> wants to run a command". Read loosely: the request parser may not carry it yet.
 */
export function execRequestTitle(approval: { kind: string; request: object }): string | undefined {
  if (approval.kind !== "exec") {
    return undefined;
  }
  const title = (approval.request as { title?: unknown }).title;
  return typeof title === "string" && title.trim() ? title.trim() : undefined;
}

const DECISION_ORDER = ["deny", "allow-always", "allow-once"] as const;

/**
 * One button order on every approval card, sidebar row and dialog: Deny first, the primary "Allow once" last (the
 * modal rule: dismiss first, confirm last). Decisions the request does not allow are left out.
 */
export function approvalDecisionOrder<D extends string>(decisions: readonly D[]): D[] {
  return DECISION_ORDER.filter((d) => (decisions as readonly string[]).includes(d)) as string[] as D[];
}
