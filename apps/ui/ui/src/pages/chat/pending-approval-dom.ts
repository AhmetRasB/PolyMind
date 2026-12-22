// POLYMIND: pending approval cards in the DOM of a chat pane.
const PENDING_APPROVAL_SELECTOR = ".chat-inline-approval, .agent-chat__mobile-approval";

/**
 * POLYMIND: true while this chat pane shows an approval card that still waits for an answer. Esc must not stop the
 * run then: stopping it turns the pending card into "Denied" without the user deciding (Stop is still a button).
 */
export function chatPaneHasPendingApproval(from: Element | null | undefined): boolean {
  if (typeof from?.closest !== "function") {
    return false;
  }
  const pane = from?.closest("openclaw-chat-pane") ?? from?.closest("section.chat") ?? from;
  if (!pane) {
    return false;
  }
  return [...pane.querySelectorAll(PENDING_APPROVAL_SELECTOR)].some((card) => card.querySelector("button") !== null);
}
