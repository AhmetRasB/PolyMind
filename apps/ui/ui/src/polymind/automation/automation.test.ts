import { describe, expect, it } from "vitest";
import type { CronJob } from "../../api/types.ts";
import { DEFAULT_CRON_FORM } from "../../lib/cron/editor-state.ts";
import { jobToForm } from "../../lib/cron/form.ts";
import { formatWhen, runRefusal, scheduleSummary } from "./board-logic.ts";
import { seededCardText, ta } from "./strings.ts";

function job(extra: Record<string, unknown> = {}): CronJob {
  return {
    id: "a1",
    name: "Morning repo summary",
    enabled: true,
    createdAtMs: 1,
    updatedAtMs: 1,
    schedule: { kind: "cron", expr: "0 9 * * 1-5" },
    sessionTarget: "isolated",
    wakeMode: "now",
    payload: { kind: "agentTurn", message: "Summarise the repository." },
    delivery: { mode: "none" },
    state: {},
    ...extra,
  } as unknown as CronJob;
}

describe("automation editor mapping", () => {
  it("reads the project folder and the permission opt-ins from the job", () => {
    const form = jobToForm(
      job({ projectDir: "/work/app", permissions: { editProject: true, network: true } }),
      DEFAULT_CRON_FORM,
    );
    expect(form.projectDir).toBe("/work/app");
    expect(form.permEditProject).toBe(true);
    expect(form.permExecuteSafe).toBe(false);
    expect(form.permNetwork).toBe(true);
  });

  it("defaults to the restricted, read-only policy when nothing is opted into", () => {
    const form = jobToForm(job(), DEFAULT_CRON_FORM);
    expect(form.projectDir).toBe("");
    expect(form.permEditProject).toBe(false);
    expect(form.permExecuteSafe).toBe(false);
    expect(form.permNetwork).toBe(false);
  });
});

describe("automation strings", () => {
  it("fills parameters", () => {
    expect(ta("everyHours", { n: 6 })).toContain("6");
  });
});

describe("seeded card text", () => {
  const prompt = "Proactive check ({{now}}). Look at the current workspace, open todos and recent activity. If something needs attention, reply.";
  it("never shows the {{now}} template", () => {
    expect(seededCardText(prompt, "prompt")).not.toContain("{{now}}");
    expect(seededCardText("Check {{now}} again", "prompt")).toBe("Check again");
  });
  it("leaves other text and titles alone", () => {
    expect(seededCardText("Morning summary", "title")).toBe("Morning summary");
    expect(seededCardText("Proactive check", "title")).toBe("Proactive check");
  });
});

describe("workboard helpers", () => {
  it("summarises interval schedules without showing 0 minutes", () => {
    expect(scheduleSummary({ schedule: { kind: "every", everyMs: 30_000 } })).toBe(ta("everySeconds", { n: 30 }));
    expect(scheduleSummary({ schedule: { kind: "every", everyMs: 5 * 60_000 } })).toBe(ta("everyMinutes", { n: 5 }));
    expect(scheduleSummary({ schedule: { kind: "every", everyMs: 2 * 3_600_000 } })).toBe(ta("everyHours", { n: 2 }));
    expect(scheduleSummary({ schedule: { kind: "cron", expr: "0 9 * * *" } })).toBe("0 9 * * *");
    expect(scheduleSummary({ schedule: null })).toBe("");
  });
  it("does not leave a dangling separator for a one-shot without a time", () => {
    expect(scheduleSummary({ schedule: { kind: "at" } })).toBe(ta("once"));
    expect(scheduleSummary({ schedule: { kind: "at", at: "not a date" } })).toBe(ta("once"));
    expect(scheduleSummary({ schedule: { kind: "at", at: "2030-01-02T09:00:00Z" } })).toContain(ta("once") + " · ");
  });
  it("formats only real timestamps", () => {
    expect(formatWhen(null)).toBe("");
    expect(formatWhen(Number.NaN)).toBe("");
    const now = Date.parse("2030-01-02T12:00:00");
    expect(formatWhen(now + 60_000, now)).not.toBe("");
  });
  it("explains a refused run instead of saying nothing is running", () => {
    expect(runRefusal("already-running")).toBe(ta("alreadyRunning"));
    expect(runRefusal("already-running")).not.toBe(ta("emptyRunning"));
    expect(runRefusal("invalid-spec")).toBe(ta("emptyPrompt"));
    expect(runRefusal("something-new")).toBe(ta("actionFailed"));
    expect(runRefusal(undefined)).toBe(ta("actionFailed"));
  });
});
