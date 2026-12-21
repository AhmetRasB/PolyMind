// POLYMIND: "try again" and "edit and resend" on a user message. The transcript components know the text; the
// chat pane knows how to send and how to fill the composer. This registry connects them without threading new
// props through the whole transcript: the pane registers its handler per session key on every render.

export type ResendMode = "send" | "edit";
export type ResendHandler = (text: string, mode: ResendMode) => void;

const handlers = new Map<string, ResendHandler>();

export function registerResendHandler(sessionKey: string, handler: ResendHandler): void {
  handlers.set(sessionKey, handler);
}

/** Returns false when no pane is registered for the session or the text is empty. */
export function resendMessage(sessionKey: string | undefined, text: string, mode: ResendMode): boolean {
  const body = text.trim();
  const handler = sessionKey ? handlers.get(sessionKey) : undefined;
  if (!handler || !body) {
    return false;
  }
  handler(body, mode);
  return true;
}

export function canResend(sessionKey: string | undefined): boolean {
  return Boolean(sessionKey && handlers.has(sessionKey));
}
