// POLYMIND: why a tool did not run, as the user should read it. The engine answers every closed approval with "The
// user denied permission to run `x`." plus a reason; when nobody answered (the run was stopped with Stop or Esc, the
// app closed, or the time ran out) the reason says so, and the card must read "Stopped" or "Timed out", never
// "Denied". The server may also send the outcome itself (`details.polymindOutcome`).
import { ct } from "./i18n.ts";

export type ToolOutcome = "denied" | "stopped" | "timed-out" | "plan-blocked";

type CardLike = { details?: unknown; outputText?: string | null; isError?: boolean };

const DENIED_PREFIX = "The user denied permission";

/** Reasons the engine and the approval gate write when no one answered (crates/pm-ui-server gate.rs, pm-engine). */
const STOPPED_REASONS = ["cancelled", "run cancelled", "application closing", "permission request dropped"];
const TIMEOUT_REASONS = ["approval expired", "approval timed out"];

function engineReason(text: string): string | null {
  const m = /\bReason: (.+?)\s*$/su.exec(text);
  return m?.[1] ? m[1].trim().toLowerCase() : null;
}

/** The outcome of a tool card the server did not run, or undefined for a normal result. */
export function polymindToolOutcome(card: CardLike): ToolOutcome | undefined {
  const details = card.details && typeof card.details === "object" ? (card.details as Record<string, unknown>) : null;
  const coded = details?.polymindOutcome;
  if (coded === "stopped" || coded === "timed-out" || coded === "plan-blocked") {
    return coded;
  }
  const text = typeof card.outputText === "string" ? card.outputText : "";
  const deniedByText = card.isError === true && text.startsWith(DENIED_PREFIX);
  if (coded === "denied" || deniedByText) {
    const reason = text.startsWith(DENIED_PREFIX) ? engineReason(text) : null;
    if (reason && TIMEOUT_REASONS.includes(reason)) {
      return "timed-out";
    }
    if (reason && STOPPED_REASONS.includes(reason)) {
      return "stopped";
    }
    return "denied";
  }
  if (card.isError === true && text.startsWith("Plan mode is active")) {
    return "plan-blocked";
  }
  return undefined;
}

/** The short label of an outcome in the UI language. */
export function toolOutcomeText(outcome: ToolOutcome): string {
  switch (outcome) {
    case "denied":
      return ct("tool.denied");
    case "stopped":
      return ct("tool.stopped");
    case "timed-out":
      return ct("tool.timedOut");
    case "plan-blocked":
      return ct("tool.planBlocked");
  }
}

