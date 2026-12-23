// POLYMIND: chat errors from the Polymind server, worded by their stable `details.code` (crates/pm-ui-server: send.rs,
// ctx.rs, sessions.rs, conn.rs) instead of the server's English text. Unknown codes give null: the caller shows the
// server's text as before. Notice frames carry a `code` too; the fixed ones are worded here in the UI language.
import { serverCodeText } from "../common/server-errors.ts";
import { ct, type ChatKey } from "./i18n.ts";

/** The server's detail code of a failed call (`error.details.code`), when there is one. */
export function serverErrorCode(error: unknown): string | null {
  const details = (error as { details?: unknown } | null)?.details;
  const code = details && typeof details === "object" ? (details as { code?: unknown }).code : undefined;
  return typeof code === "string" && code ? code : null;
}

function errorMessage(error: unknown): string {
  if (error instanceof Error) {
    return error.message;
  }
  const message = (error as { message?: unknown } | null)?.message;
  return typeof message === "string" ? message : typeof error === "string" ? error : "";
}

/** Longest model name echoed back in a message. */
const MAX_MODEL = 80;

function quotedModel(message: string): string | null {
  const m = /model '([^']+)'/u.exec(message);
  if (!m?.[1]) {
    return null;
  }
  const chars = [...m[1].trim()];
  return chars.length > MAX_MODEL ? `${chars.slice(0, MAX_MODEL - 1).join("")}…` : chars.join("");
}

/** The UI text for a known chat server code, or null. */
export function chatServerCodeText(code: string | null | undefined, message = ""): string | null {
  switch (code) {
    case "attachment_too_many": {
      const max = /at most (\d+)/u.exec(message)?.[1];
      return max ? ct("code.attachmentTooMany", { max }) : ct("code.attachmentTooManyBare");
    }
    case "attachment_too_large":
      return ct("code.attachmentTooLarge");
    case "attachment_invalid":
      return ct("code.attachmentInvalid");
    case "attachment_store_failed":
      return ct("code.attachmentStoreFailed");
    case "session_not_found":
      return ct("code.sessionNotFound");
    case "unknown_model": {
      const model = quotedModel(message);
      return model ? ct("code.unknownModel", { model }) : ct("code.unknownModelBare");
    }
    case "malformed_request":
      return ct("code.malformedRequest");
    case "device_revoked":
      return ct("code.deviceRevoked");
    case "message_empty":
      return ct("code.messageEmpty");
    case "main_session_protected":
      return ct("code.mainSessionProtected");
    default:
      return null;
  }
}

/**
 * The UI text for a failed call with a known server code, or null: the chat codes above, then the codes every page
 * shares (common/server-errors.ts: key_exists, provider_exists, key_*, FILE_NOT_ALLOWED, FILE_TYPE_NOT_OPENABLE,
 * private_network_url). An `unknown_model` that names `details.refs` (settings saves) lists those refs.
 */
export function chatServerErrorText(error: unknown): string | null {
  const code = serverErrorCode(error);
  const refs = (error as { details?: { refs?: unknown } } | null)?.details?.refs;
  if (code === "unknown_model" && Array.isArray(refs) && refs.length > 0) {
    return serverCodeText(error);
  }
  return chatServerCodeText(code, errorMessage(error)) ?? serverCodeText(error);
}

/** Notice codes whose text has no values (translate.rs `notice_code`). Others keep the server's text. */
const NOTICE_KEYS: Readonly<Record<string, ChatKey>> = {
  nothing_to_compact: "notice.nothingToCompact",
  nothing_to_carry_over: "notice.nothingToCarryOver",
  clear_needs_new_chat: "notice.clearNeedsNewChat",
  team_empty: "notice.teamEmpty",
  // pm-engine's own /stop (slash_text::STOPPED / NOTHING_TO_STOP), e.g. sent on a chat the page has not opened yet
  stopped: "stop.done",
  nothing_to_stop: "stop.nothing",
};

/** A notice frame's text in the UI language when its code is a fixed one, else the server's text. */
export function chatNoticeText(code: unknown, message: string): string {
  if (code === "unknown_command") {
    // "Unknown command /foo. Type /help ..." or "Bilinmeyen komut: /foo. ...": the name is the first word with a slash
    const name = /(?:^|\s)\/(\S+?)\.?(?:\s|$)/u.exec(message)?.[1];
    return name ? ct("notice.unknownCommand", { name }) : message;
  }
  const key = typeof code === "string" ? NOTICE_KEYS[code] : undefined;
  return key ? ct(key) : message;
}
