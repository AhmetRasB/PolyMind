// POLYMIND: Council failure text helpers (pure): classify raw agent errors and shorten them for display.
import { formatUiError } from "../../lib/format-error.ts";
import { tc, type CouncilStringKey } from "./strings.ts";

export type ErrorKind = "notFound" | "auth" | "timeout" | "cancelled" | "other";

const CANCEL_RE = /\b(cancell?ed|aborted)\b|[iİ]ptal edildi|durduruldu/iu;
const NOT_FOUND_RE = /\bENOENT\b|no such file or directory|command not found|program not found/iu;
const AUTH_RE =
  /not logged in|please run \/?login|\/login\b|failed to authenticate|authentication[_ ]error|invalid api key|invalid x-api-key|unauthori[sz]ed|\b401\b/iu;
const TIMEOUT_RE = /timed? ?out\b|deadline exceeded/iu;

/** Short, readable version of a raw failure text (first meaningful line, no stack trace, no prompt dump). */
export function classifyError(raw: string | null | undefined, max = 200): { kind: ErrorKind; short: string } {
  const text = (raw ?? "").trim();
  if (!text) {
    return { kind: "other", short: "" };
  }
  let kind: ErrorKind = "other";
  if (CANCEL_RE.test(text.slice(0, 400))) {
    kind = "cancelled";
  } else if (NOT_FOUND_RE.test(text)) {
    kind = "notFound";
  } else if (AUTH_RE.test(text)) {
    kind = "auth";
  } else if (TIMEOUT_RE.test(text)) {
    kind = "timeout";
  }
  const lines = text
    .split(/\r?\n/u)
    .map((l) => l.trim())
    .filter((l) => l && !/^at\s/u.test(l) && !/^\{?\s*(errno|code|syscall|path|spawnargs|cmd)\b/u.test(l) && !/^[}\]]/u.test(l));
  const first = (lines[0] ?? text).replace(/^(?:[A-Za-z]*Error:\s*)+/u, "");
  return { kind, short: truncateText(first, max) };
}

/** Shortens `text` to at most `max` characters (with "…"), never cutting an emoji or other astral character in half. */
export function truncateText(text: string, max: number): string {
  if (text.length <= max) {
    return text;
  }
  const chars = Array.from(text);
  return chars.length > max ? `${chars.slice(0, Math.max(0, max - 1)).join("").trimEnd()}…` : text;
}

const FAILURE_IN_CONTENT = [
  /^\s*(?:API )?Error:/iu,
  /failed to authenticate/iu,
  /not logged in/iu,
  /please run \/?login/iu,
  /invalid (?:x-)?api[- ]key/iu,
  /\bspawn \S+ ENOENT\b/u,
  /No such file or directory \(os error/iu,
];

/** Older servers report a CLI that printed its login/spawn error as a "successful" answer. */
export function looksLikeFailure(content: string): boolean {
  const text = content.trim();
  if (!text || text.length > 500) {
    return false;
  }
  return FAILURE_IN_CONTENT.some((re) => re.test(text));
}

export function isCancelledText(raw: string | null | undefined): boolean {
  return CANCEL_RE.test((raw ?? "").slice(0, 400));
}

/** Longest task the server takes (characters, `MAX_PROMPT_CHARS` there). */
export const MAX_TASK_CHARS = 60_000;

/**
 * Council refusals by their stable `details.code` (polymind_council.rs, tests/council.rs). The server's text is only
 * shown for codes not listed here.
 */
const SERVER_CODES: Readonly<Record<string, CouncilStringKey>> = {
  COUNCIL_UNKNOWN_RUN: "errUnknownRun",
  COUNCIL_PROMPT_TOO_LONG: "errPromptTooLong",
  COUNCIL_PROMPT_REQUIRED: "errPromptRequired",
  COUNCIL_FOLDER_NOT_FOUND: "errFolderMissing",
  COUNCIL_PROJECT_NOT_FOUND: "errFolderMissing",
  COUNCIL_PROJECT_REQUIRED: "errFolderMissing",
  COUNCIL_NO_ACTIVE_STEP: "errNoActiveStep",
  // A malformed roles value (the page always sends an object): a plain "could not save the roles" (S2-180).
  COUNCIL_INVALID_ROLES: "errInvalidRoles",
  COUNCIL_BUSY: "errBusy",
  COUNCIL_UNKNOWN_SESSION: "errUnknownSession",
  COUNCIL_SESSION_OTHER_PROJECT: "errSessionOtherProject",
  COUNCIL_NO_PLAN: "errNoPlan",
  COUNCIL_NOT_READY: "errNotReady",
  COUNCIL_HISTORY_NOT_FOUND: "errHistoryNotFound",
  COUNCIL_HISTORY_EMPTY: "historyNoData",
  COUNCIL_UNKNOWN_AGENT: "errNotFound",
  COUNCIL_MEMBER_UNAVAILABLE: "errMemberUnavailable",
  COUNCIL_ROLES_UNAVAILABLE: "errMemberUnavailable",
  COUNCIL_INVALID_MODEL: "errInvalidModel",
  COUNCIL_RUN_ID_USED: "errAlreadyStarted",
  COUNCIL_PROJECT_IS_ROOT: "errRootFolder",
  COUNCIL_FOLDER_IS_ROOT: "errRootFolder",
  COUNCIL_PROJECT_TOO_BROAD: "errBroadFolder",
};

/** The council string key of a failed request's `details.code`, or null when the code is not one the page words. */
export function councilErrorKey(e: unknown): CouncilStringKey | null {
  const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
  return typeof code === "string" ? (SERVER_CODES[code] ?? null) : null;
}

/** A failed council request in the UI language: known server refusals (by code) get a sentence with what to do. */
export function councilErrorText(e: unknown): string {
  const key = councilErrorKey(e);
  if (key) {
    return tc(key, { max: MAX_TASK_CHARS.toLocaleString() });
  }
  return formatUiError(e);
}
