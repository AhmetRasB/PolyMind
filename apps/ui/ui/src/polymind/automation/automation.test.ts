import { describe, expect, it } from "vitest";
import type { CronJob } from "../../api/types.ts";
import { DEFAULT_CRON_FORM } from "../../lib/cron/editor-state.ts";
import { jobToForm } from "../../lib/cron/form.ts";
import { countText, durationText, formatWhen, runRefusal, scheduleSummary, utcOffsetAt } from "./board-logic.ts";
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

describe("workboard run details", () => {
  it("explains a paused automation with a full sentence", () => {
    expect(runRefusal("disabled")).toBe(ta("pausedRefusal"));
  });
  it("writes long runs in minutes and hours instead of thousands of seconds", () => {
    expect(durationText(0)).toBe(ta("duration", { n: 1 }));
    expect(durationText(42_400)).toBe(ta("duration", { n: 42 }));
    expect(durationText(59_600)).toBe(ta("durationMin", { n: 1 }));
    expect(durationText(5 * 60_000)).toBe(ta("durationMin", { n: 5 }));
    expect(durationText(3_600_000)).toBe(ta("durationHours", { n: 1 }));
    expect(durationText(90 * 60_000)).toBe(ta("durationHoursMin", { h: 1, m: 30 }));
    expect(durationText(undefined)).toBe("");
    expect(durationText(Number.NaN)).toBe("");
    expect(durationText(-5)).toBe("");
  });
  it("groups large token counts", () => {
    expect(countText(12)).toBe("12");
    expect(countText(1_234_567).replace(/\D/g, "")).toBe("1234567");
    expect(countText(1_234_567).length).toBeGreaterThan("1234567".length);
  });
  it("writes the device's UTC offset like the scheduler does", () => {
    const at = Date.parse("2030-06-01T12:00:00Z");
    const offset = utcOffsetAt(at);
    expect(offset).toMatch(/^[+-]\d{2}:\d{2}$/);
    const minutes = -new Date(at).getTimezoneOffset() || 0; // UTC: -0 would not equal 0 below
    const [h, m] = offset.slice(1).split(":").map(Number);
    expect((offset.startsWith("-") ? -1 : 1) * (h! * 60 + m!) || 0).toBe(minutes);
    if (minutes === 0) {
      expect(offset).toBe("+00:00");
    }
  });
});
