// S2-169: tool cards the server did not run because of Stop, Esc or a timeout read as skipped, like denied ones.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import type { ToolCard } from "./chat-types.ts";
import { resolveToolCardOutcome } from "./tool-cards.ts";
import * as toolCards from "./tool-cards.ts";

const card = (extra: Partial<ToolCard>): ToolCard => ({ id: "t1", name: "run_command", completed: true, ...extra });

describe("Polymind tool card outcome", () => {
  it("gives denied, stopped and timed-out calls the skipped status", () => {
    for (const outcome of ["denied", "stopped", "timed-out"]) {
      expect(resolveToolCardOutcome(card({ isError: true, details: { polymindOutcome: outcome } }), false), outcome).toBe(
        "skipped",
      );
    }
  });

  it("reads stopped and timed-out from a reloaded transcript's text", () => {
    const text = (reason: string) => `The user denied permission to run \`ls\`. Reason: ${reason}`;
    expect(resolveToolCardOutcome(card({ isError: true, outputText: text("run cancelled") }), false)).toBe("skipped");
    expect(resolveToolCardOutcome(card({ isError: true, outputText: text("approval expired") }), false)).toBe("skipped");
    expect(resolveToolCardOutcome(card({ isError: true, outputText: text("no") }), false)).toBe("skipped");
  });

  it("keeps Plan-blocked calls blocked and real errors failed", () => {
    expect(resolveToolCardOutcome(card({ isError: true, details: { polymindOutcome: "plan-blocked" } }), false)).toBe(
      "blocked",
    );
    expect(resolveToolCardOutcome(card({ isError: true, outputText: "exit code 1" }), false)).toBe("failed");
  });

  it("drops the unused exports", () => {
    expect("readPolymindToolOutcome" in toolCards).toBe(false);
    const here = dirname(fileURLToPath(import.meta.url));
    expect(readFileSync(join(here, "../../components/sidebar-approval-decisions.ts"), "utf8")).not.toContain(
      "inboxDecisionOrder",
    );
  });
});
