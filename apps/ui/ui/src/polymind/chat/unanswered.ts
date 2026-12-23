// POLYMIND: a question the user stopped before any answer came (S1-33). pm-engine stores `unanswered: "stopped"` on
// that user message and the server sends it as `polymindUnanswered` (convert.rs), so the chat can show "Stopped before
// an answer" with a Retry under it, also after a reload.

export type UnansweredReason = "stopped";

/** Why the last message of a group was left without an answer, or null when it was not (or the reason is unknown). */
export function groupUnanswered(messages: readonly { message: unknown }[]): UnansweredReason | null {
  const last = messages.at(-1)?.message as { role?: unknown; polymindUnanswered?: unknown } | null | undefined;
  if (!last || (last.role !== undefined && last.role !== "user")) {
    return null;
  }
  return last.polymindUnanswered === "stopped" ? "stopped" : null;
}
