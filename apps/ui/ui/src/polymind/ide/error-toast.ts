// POLYMIND: Code view error toasts (S2-05). A known server error is shown in the reader's language. An unknown git or
// OS message (English, often long) is not put in the headline: the headline is translated and the raw text sits in a
// folded "Details" part under it.
import { showToast } from "../../lib/toast.ts";
import { errorParts } from "./api.ts";
import { pi, type IdeKey } from "./i18n.ts";

export type ErrorToastParts = { headline: string; raw: string | null };

/** The headline and the folded raw text of a failed action. `key` is a text with an `{error}` slot. */
export function errorToastParts(key: IdeKey, error: unknown): ErrorToastParts {
  const p = errorParts(error);
  if (!p.text) {
    return { headline: pi(key, { error: pi("err.generic") }), raw: null };
  }
  if (p.known) {
    return { headline: pi(key, { error: p.text }), raw: null };
  }
  return { headline: pi(key, { error: pi("err.unknownCause") }), raw: p.text };
}

function foldedMessage(headline: string, raw: string): Node | string {
  if (typeof document === "undefined") {
    return headline;
  }
  const frag = document.createDocumentFragment();
  frag.append(document.createTextNode(headline));
  const details = document.createElement("details");
  details.className = "ide-error-details";
  const summary = document.createElement("summary");
  summary.textContent = pi("err.details");
  const pre = document.createElement("pre");
  pre.style.whiteSpace = "pre-wrap";
  pre.style.margin = "4px 0 0";
  pre.style.maxHeight = "8em";
  pre.style.overflow = "auto";
  pre.textContent = raw;
  details.append(summary, pre);
  frag.append(details);
  return frag;
}

/** Shows a failed action as an error toast (translated headline, raw text folded). */
export function showErrorToast(key: IdeKey, error: unknown): void {
  const parts = errorToastParts(key, error);
  const message = parts.raw === null ? parts.headline : foldedMessage(parts.headline, parts.raw);
  void showToast({
    severity: "error",
    message,
    // no DOM (tests): the raw text still reaches the toast, as its second line
    ...(parts.raw !== null && typeof message === "string" ? { description: parts.raw } : {}),
  });
}
