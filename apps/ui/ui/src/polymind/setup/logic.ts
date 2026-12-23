// POLYMIND: pure helpers for the setup wizard (no Solid, no i18n, so they are easy to test).

/** Keep the list order (not the click order) and drop ids that are no longer in the list. */
export function orderPicked(order: readonly string[], picked: readonly string[]): string[] {
  return order.filter((id) => picked.includes(id));
}

/** "Add more providers": the ones that already work are done, so they are not walked through again. */
export function pickedForMore(picked: readonly string[], outcomes: Readonly<Record<string, { state: string } | undefined>>): string[] {
  return picked.filter((id) => outcomes[id]?.state !== "ok");
}

/** The label of the key a save added, by comparing the labels before and after (null when it cannot be told). */
export function addedKeyLabel(before: readonly string[], after: readonly string[]): string | null {
  const added = after.filter((l) => !before.includes(l));
  return added.length === 1 ? added[0]! : null;
}

/** The app's landing places (home, a chat, a new session): the only places the first-run wizard may take over. */
export function isLandingPath(pathname: string): boolean {
  const path = pathname.replace(/\/+$/, "");
  return path === "" || path === "/" || path === "/chat" || path.startsWith("/chat/") || path === "/new" || path.startsWith("/new/");
}

/** Where the wizard is. Kept in sessionStorage so a reload opens the same step and provider (S2-150). */
export type WizardStep = "welcome" | "pick" | "key" | "done";
export type SavedOutcome = { state: "ok"; latencyMs: number } | { state: "skipped" };
export type SavedWizard = { step: WizardStep; picked: string[]; index: number; outcomes: Record<string, SavedOutcome> };

export const WIZARD_STORAGE_KEY = "polymind.setup.wizard.v1";
const STEPS: readonly WizardStep[] = ["welcome", "pick", "key", "done"];
const ID = /^[A-Za-z0-9._:-]{1,80}$/;

/**
 * What is saved: step, picks, position and the finished outcomes. Never the key being typed. A failed test is left
 * out on purpose: its text may carry a provider message, and after a reload the user simply tries again.
 */
export function encodeWizard(state: {
  step: WizardStep;
  picked: readonly string[];
  index: number;
  outcomes: Readonly<Record<string, { state: string; latencyMs?: number } | undefined>>;
}): string {
  const outcomes: Record<string, SavedOutcome> = {};
  for (const [id, o] of Object.entries(state.outcomes)) {
    if (o?.state === "ok") {
      outcomes[id] = { state: "ok", latencyMs: Math.max(0, Math.round(Number(o.latencyMs) || 0)) };
    } else if (o?.state === "skipped") {
      outcomes[id] = { state: "skipped" };
    }
  }
  return JSON.stringify({ step: state.step, picked: [...state.picked], index: state.index, outcomes });
}

/** Reads a saved wizard back; anything odd gives null (start fresh) or is dropped. */
export function decodeWizard(raw: string | null | undefined): SavedWizard | null {
  if (!raw) {
    return null;
  }
  let v: unknown;
  try {
    v = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!v || typeof v !== "object") {
    return null;
  }
  const o = v as Record<string, unknown>;
  const step = STEPS.includes(o.step as WizardStep) ? (o.step as WizardStep) : null;
  if (!step) {
    return null;
  }
  const picked = Array.isArray(o.picked) ? [...new Set(o.picked.filter((x): x is string => typeof x === "string" && ID.test(x)))] : [];
  const rawIndex = typeof o.index === "number" && Number.isInteger(o.index) ? o.index : 0;
  const index = Math.min(Math.max(rawIndex, 0), Math.max(picked.length - 1, 0));
  const outcomes: Record<string, SavedOutcome> = {};
  if (o.outcomes && typeof o.outcomes === "object") {
    for (const [id, x] of Object.entries(o.outcomes as Record<string, unknown>)) {
      const s = (x as { state?: unknown } | null)?.state;
      if (!ID.test(id)) {
        continue;
      }
      if (s === "ok") {
        const ms = Number((x as { latencyMs?: unknown }).latencyMs);
        outcomes[id] = { state: "ok", latencyMs: Number.isFinite(ms) && ms >= 0 ? Math.round(ms) : 0 };
      } else if (s === "skipped") {
        outcomes[id] = { state: "skipped" };
      }
    }
  }
  // a key step with nothing picked cannot be shown
  return { step: step === "key" && picked.length === 0 ? "pick" : step, picked, index, outcomes };
}

/** Back inside the key step: the previous provider, or the pick list from the first one. */
export function wizardBack(step: WizardStep, index: number): { step: WizardStep; index: number } {
  if (step === "key") {
    return index > 0 ? { step: "key", index: index - 1 } : { step: "pick", index: 0 };
  }
  if (step === "pick") {
    return { step: "welcome", index };
  }
  if (step === "done") {
    return { step: "pick", index: 0 };
  }
  return { step: "welcome", index };
}
