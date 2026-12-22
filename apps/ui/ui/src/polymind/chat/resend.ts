// POLYMIND: "try again" and "edit and resend" on a user message. The transcript components know the text; the
// chat pane knows how to send and how to fill the composer. This registry connects them without threading new
// props through the whole transcript: the pane registers its handler per session key on every render.
//
// Several panes can show the same session (split view), and a pane can switch sessions or be closed. Each pane
// therefore owns its registration: registering returns a disposer that removes exactly that handler, and the most
// recent live registration of a session wins. A closed pane or one that moved to another session never receives the
// resend of a message it no longer shows. A pane registers only while it can send into its chat (not for a read-only,
// archived or catalog chat), and `canResend` is reactive, so the buttons are hidden where they could do nothing.
import { createSignal } from "solid-js";

export type ResendMode = "send" | "edit";
export type ResendHandler = (text: string, mode: ResendMode) => void;

const handlers = new Map<string, ResendHandler[]>();
// Bumped when a session gains its first or loses its last handler (written from pane renders, hence ownedWrite).
const [revision, setRevision] = createSignal(0, { ownedWrite: true });
const bump = () => setRevision((n) => n + 1);

/** Registers `handler` for `sessionKey`; the returned function removes this registration (and only this one). */
export function registerResendHandler(sessionKey: string, handler: ResendHandler): () => void {
  const list = handlers.get(sessionKey) ?? [];
  const without = list.filter((h) => h !== handler);
  without.push(handler);
  handlers.set(sessionKey, without);
  if (list.length === 0) {
    bump();
  }
  return () => {
    const current = handlers.get(sessionKey);
    if (!current) {
      return;
    }
    const rest = current.filter((h) => h !== handler);
    if (rest.length > 0) {
      handlers.set(sessionKey, rest);
    } else {
      handlers.delete(sessionKey);
      bump();
    }
  };
}

function latest(sessionKey: string | undefined): ResendHandler | undefined {
  return sessionKey ? handlers.get(sessionKey)?.at(-1) : undefined;
}

/** Returns false when no pane is registered for the session or the text is empty. */
export function resendMessage(sessionKey: string | undefined, text: string, mode: ResendMode): boolean {
  const body = text.trim();
  const handler = latest(sessionKey);
  if (!handler || !body) {
    return false;
  }
  handler(body, mode);
  return true;
}

/** Reactive: true while an open pane that can send shows this session. */
export function canResend(sessionKey: string | undefined): boolean {
  revision();
  return Boolean(latest(sessionKey));
}
