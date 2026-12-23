// POLYMIND: finds the stopped reply a chat ends with and the question it answers (S1-32).
import { readSessionMessageIdentity } from "@openclaw/gateway-client/browser";
import { asNullableRecord } from "@openclaw/normalization-core/record-coerce";
import { extractTextCached } from "../../../lib/chat/message-extract.ts";
import { assistantMessageIsStopped } from "../chat-assistant-reply.ts";
import { persistedMessageEntryId } from "../chat-thread-items.ts";
import type { StoppedReplyQuestion } from "./chat-stopped-note.tsx";

export function lastStoppedReply(
  messages: readonly unknown[],
): { owns: (message: unknown) => boolean; question: StoppedReplyQuestion } | null {
  const reply = messages.at(-1);
  if (asNullableRecord(reply)?.role !== "assistant" || !assistantMessageIsStopped(reply)) {
    return null;
  }
  const question = messages.findLast((message) => asNullableRecord(message)?.role === "user");
  const id = readSessionMessageIdentity(reply)?.id;
  return {
    // a row may show a copy of the message, so the stored id counts too
    owns: (message) =>
      message === reply || Boolean(id && readSessionMessageIdentity(message)?.id === id),
    question: {
      text: extractTextCached(question) ?? "",
      messageId: question ? persistedMessageEntryId(question) : null,
    },
  };
}
