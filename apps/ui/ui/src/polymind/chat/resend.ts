// POLYMIND: "try again" and "edit and resend" on a user message. The transcript components know the text; the
// chat pane knows how to send and how to fill the composer. This registry connects them without threading new
// props through the whole transcript: the pane registers its handler per session key on every render.
//
// Several panes can show the same session (split view), and a pane can switch sessions or be closed. Each pane
// therefore owns its registration: registering returns a disposer that removes exactly that handler, and the most
// recent live registration of a session wins. A closed pane or one that moved to another session never receives the
// resend of a message it no longer shows. A pane registers only while it can send into its chat (not for a read-only,
// archived or catalog chat), and `canResend` is reactive, so the buttons are hidden where they could do nothing.
//
// "Try again" itself does not go through the pane: the server answers the stored message again in place (S2-29,
// `retryInPlace` below) and every window reloads the chat. Only a message that cannot be answered in place is sent
// as a new one, and only when the user says so.
import { createSignal } from "solid-js";
import { showConfirmDialog } from "../../components/confirm-dialog.ts";
import { generateUUID } from "../../lib/uuid.ts";
import { localizeServerError } from "../common/server-errors.ts";
import { ct } from "./i18n.ts";
import { chatServerErrorText, serverErrorCode } from "./server-codes.ts";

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

export type RetryRequest = (method: string, params: Record<string, unknown>) => Promise<unknown>;

/**
 * The stored id of the message whose footer holds `button`: the last bubble of its group, the one whose text the
 * footer buttons use. Null for a message that is not stored yet.
 */
export function messageIdOf(button: Element): string | null {
  const bubbles = button.closest(".chat-group")?.querySelectorAll<HTMLElement>(".chat-bubble[data-message-id]");
  return bubbles?.[bubbles.length - 1]?.dataset.entryId?.trim() || null;
}

const retrying = new Set<string>();

/**
 * Answers the stored message `messageId` again in place. What comes after it is removed, so the user is asked first
 * (the server refuses until the call names the number of messages it removes). Returns the text of a failure to show,
 * or null when it started or the user said no.
 */
export async function retryInPlace(
  request: RetryRequest | undefined,
  target: { sessionKey: string; messageId: string | null; text: string },
): Promise<string | null> {
  const { sessionKey, messageId, text } = target;
  if (!request) {
    return localizeServerError("Not connected");
  }
  if (!messageId) {
    return ct("retry.notStored");
  }
  if (retrying.has(sessionKey)) {
    return null;
  }
  retrying.add(sessionKey);
  try {
    let removes: number | undefined;
    for (;;) {
      try {
        await request("chat.send", {
          sessionKey,
          message: "",
          idempotencyKey: generateUUID(),
          retryMessageId: messageId,
          ...(removes === undefined ? {} : { retryRemoves: removes }),
        });
        return null;
      } catch (error) {
        const code = serverErrorCode(error);
        if (code === "retry_removes_messages") {
          const count = (error as { details: { removes?: unknown } }).details.removes;
          // asked again only when something new arrived while the dialog was open
          if (typeof count !== "number" || count === removes) {
            return failureText(error);
          }
          const agreed = await showConfirmDialog({
            title: ct("retry.title"),
            message: ct("retry.body"),
            confirmLabel: ct("retry.confirm"),
            danger: true,
          });
          if (!agreed) {
            return null;
          }
          removes = count;
          continue;
        }
        if (code === "retry_needs_new_message") {
          const agreed = await showConfirmDialog({
            title: ct("retry.newTitle"),
            message: ct("retry.newBody"),
            confirmLabel: ct("retry.newConfirm"),
          });
          if (agreed) {
            resendMessage(sessionKey, text, "send");
          }
          return null;
        }
        return failureText(error);
      }
    }
  } finally {
    retrying.delete(sessionKey);
  }
}

function failureText(error: unknown): string {
  const message = error instanceof Error ? error.message : String(error);
  return chatServerErrorText(error) ?? localizeServerError(message);
}
