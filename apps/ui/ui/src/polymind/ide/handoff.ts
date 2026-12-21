// POLYMIND: "Ask the agent to change this": quotes the selected lines (path:line) into the chat composer of the session.
import type { IdeStore } from "./store.ts";
import { formatAgentQuote } from "./logic.ts";
import { extname } from "./logic.ts";
import { pi } from "./i18n.ts";
import { chatHrefFromHere, followAppLink } from "./link.ts";

const STORAGE_KEY = "polymind.ide.quote";

export async function askAgent(store: IdeStore, sel: { path: string; startLine: number; endLine: number; text: string }) {
  const text = formatAgentQuote({ ...sel, language: extname(sel.path) });
  try {
    sessionStorage.setItem(STORAGE_KEY, JSON.stringify({ text, at: Date.now() }));
  } catch {
    store.toast("error", pi("ask.failed"));
    return;
  }
  followAppLink(chatHrefFromHere());
  void deliverQuote();
}

/** Waits for the chat composer to appear and puts the pending quote into it. Safe to call more than once. */
export async function deliverQuote(): Promise<boolean> {
  const raw = sessionStorage.getItem(STORAGE_KEY);
  if (!raw) {
    return false;
  }
  let pending: { text: string; at: number };
  try {
    pending = JSON.parse(raw) as { text: string; at: number };
  } catch {
    sessionStorage.removeItem(STORAGE_KEY);
    return false;
  }
  if (Date.now() - pending.at > 60_000) {
    sessionStorage.removeItem(STORAGE_KEY);
    return false;
  }
  const { focusComposerInput, readComposerEditor } = await import("../../lib/composer-input.ts");
  const firstLine = pending.text.split("\n")[0] ?? "";
  for (let i = 0; i < 80; i++) {
    await new Promise((r) => setTimeout(r, 250));
    if (window.location.pathname.includes("/code")) {
      continue;
    }
    const inputs = [...document.querySelectorAll<HTMLTextAreaElement>('textarea[aria-label="Chat composer"], .agent-chat__input textarea')].filter(
      (el) => document.body.contains(el) && el.getClientRects().length > 0,
    );
    const input = inputs[inputs.length - 1];
    if (!input) {
      continue;
    }
    const shown = () => {
      const editor = readComposerEditor(input);
      return input.value.includes(firstLine) || Boolean(editor?.element.textContent?.includes(firstLine));
    };
    if (shown()) {
      sessionStorage.removeItem(STORAGE_KEY);
      return true;
    }
    const editor = readComposerEditor(input);
    const end = input.value.length;
    const text = `${end > 0 && !input.value.endsWith("\n") ? "\n" : ""}${pending.text}`;
    focusComposerInput(input);
    if (editor) {
      editor.replace(text, end, end);
    } else {
      input.setRangeText(text, end, end, "end");
      input.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
    }
    await new Promise((r) => setTimeout(r, 400));
    if (shown()) {
      sessionStorage.removeItem(STORAGE_KEY);
      return true;
    }
  }
  return false;
}
