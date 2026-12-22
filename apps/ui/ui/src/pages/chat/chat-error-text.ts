// POLYMIND: the text of a failed chat call. Known Polymind server codes (attachments, a deleted session, an unknown
// model, an empty message, ...) are worded in the UI language; anything else is formatted as before.
import { formatUiError } from "../../lib/format-error.ts";
import { chatServerErrorText } from "../../polymind/chat/server-codes.ts";

export function formatChatError(error: unknown, fallback = ""): string {
  return chatServerErrorText(error) ?? formatUiError(error, fallback);
}
