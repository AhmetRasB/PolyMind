import { describe, expect, it } from "vitest";
import type { CronJob } from "../../api/types.ts";
import { DEFAULT_CRON_FORM } from "../../lib/cron/editor-state.ts";
import { DEFAULT_AUTOMATIONS_FILTER } from "../../lib/cron/automations-filter.ts";
import { parseCronDurationMs } from "../../lib/cron/decimal.ts";
import { jobToForm, validateCronForm } from "../../lib/cron/form.ts";
import { cronRunNotStartedMessage, isCronRunNotStartedNotice } from "../../lib/cron/run-feedback.ts";
import { scheduleKindPatch } from "../../pages/cron/schedule-sentence.ts";
import {
  countText,
  cronText,
  durationText,
  formatWhen,
  hiddenCards,
  jobRunning,
  noticeAfterLoad,
  runRefusal,
  scheduleSummary,
  utcOffsetAt,
  withDeliveryFailures,
} from "./board-logic.ts";
import { automationRunMatcher } from "../../pages/cron/run-session-titles.ts";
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
    expect(scheduleSummary({ schedule: { kind: "cron", expr: "0 9 * * *" } })).toBe(ta("cronAt", { days: ta("everyDay"), time: "09:00" }));
    // a shape the sentence reader does not know stays as the expression
    expect(scheduleSummary({ schedule: { kind: "cron", expr: "*/7 3 * 2 *" } })).toBe("*/7 3 * 2 *");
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

describe("QA re6: automation fixes", () => {
  it("reads a decimal comma like a decimal point", () => {
    expect(parseCronDurationMs("1,5", "hours")).toBe(5_400_000);
    expect(parseCronDurationMs("1.5", "hours")).toBe(5_400_000);
    expect(parseCronDurationMs(",5", "hours")).toBe(1_800_000);
    expect(parseCronDurationMs("1,5,0", "hours")).toBeUndefined();
  });

  it("asks for whole minutes instead of rounding 1.5 minutes to 2", () => {
    const every = (everyAmount: string, everyUnit: "seconds" | "minutes" | "hours") =>
      validateCronForm({ ...DEFAULT_CRON_FORM, scheduleKind: "every", everyAmount, everyUnit, payloadText: "x" }).everyAmount;
    expect(every("1,5", "minutes")).toBe(ta("everyWholeMinutes"));
    expect(every("1.5", "minutes")).toBe(ta("everyWholeMinutes"));
    expect(every("90", "seconds")).toBe(ta("everyWholeMinutes"));
    expect(every("30", "seconds")).toBe(ta("everyAtLeastMinute"));
    expect(every("1,5", "hours")).toBeUndefined();
    expect(every("2", "minutes")).toBeUndefined();
    expect(every("0", "minutes")).toBe("cron.errors.everyAmountInvalid");
  });

  it("never switches 'delete after run' on when Once is chosen", () => {
    expect(scheduleKindPatch({ scheduleKind: "every" }, "at").deleteAfterRun).toBe(false);
    expect(scheduleKindPatch({ scheduleKind: "cron" }, "at").deleteAfterRun).toBe(false);
    expect(jobToForm(job({ schedule: { kind: "at", at: "2030-01-01T09:00:00Z" } }), DEFAULT_CRON_FORM).deleteAfterRun).toBe(false);
  });

  it("explains a Run now refused by the active hours, with the hours", () => {
    const result = { ok: true, ran: false, reason: "outside-active-hours", activeHours: { start: "09:00", end: "18:00" } } as never;
    expect(isCronRunNotStartedNotice(result)).toBe(true);
    expect(cronRunNotStartedMessage(result)).toBe(ta("outsideActiveHours", { hours: "09:00–18:00" }));
    expect(runRefusal("outside-active-hours", { start: "09:00", end: "18:00" })).toBe(ta("outsideActiveHours", { hours: "09:00–18:00" }));
    expect(runRefusal("outside-active-hours")).toBe(ta("outsideActiveHoursPlain"));
  });

  it("lists every agent's automations by default", () => {
    expect(DEFAULT_AUTOMATIONS_FILTER.agentId).toBeNull();
  });
});

describe("workboard leftovers", () => {
  it("writes simple cron schedules in words", () => {
    expect(cronText("30 8 * * 1-5")).toBe(ta("cronAt", { days: ta("weekdays"), time: "08:30" }));
    expect(cronText("0 * * * 0,6")).toBe(ta("cronHourly", { days: ta("weekends") }));
    expect(cronText("0 9-17 * * *")).toBe(ta("cronHourlyBetween", { days: ta("everyDay"), from: "09:00", until: "17:00" }));
    expect(cronText("15 6 1 * *")).toBe(ta("cronMonthly", { day: 1, time: "06:15" }));
    expect(cronText("0 7 * * 1")).toMatch(/07:00/);
    expect(cronText("not cron")).toBeNull();
  });
  it("adds the year to dates outside the current year", () => {
    const now = Date.parse("2030-06-15T12:00:00");
    expect(formatWhen(Date.parse("2030-03-01T09:00:00"), now)).not.toMatch(/2030/);
    expect(formatWhen(Date.parse("2031-03-01T09:00:00"), now)).toMatch(/2031/);
    expect(formatWhen(Date.parse("2029-12-31T09:00:00"), now)).toMatch(/2029/);
  });
  it("moves a run whose answer was not delivered to the failed column", () => {
    const ok = { kind: "run", id: "r1", deliveryStatus: "delivered" };
    const lost = { kind: "run", id: "r2", deliveryStatus: "not-delivered" };
    const quiet = { kind: "run", id: "r3", deliveryStatus: "not-requested" };
    const failed = { kind: "run", id: "r4" };
    const board = withDeliveryFailures({
      columns: { scheduled: [], running: [], done: [ok, lost, quiet], failed: [failed] },
      counts: { done: 3, failed: 1 },
    });
    expect(board.columns.done.map((c) => c.id)).toEqual(["r1", "r3"]);
    expect(board.columns.failed.map((c) => c.id)).toEqual(["r2", "r4"]);
    expect(board.counts).toEqual({ done: 2, failed: 2 });
  });
});

describe("workboard caps", () => {
  it("says how many cards a capped column leaves out", () => {
    expect(hiddenCards(42, 30)).toBe(12);
    expect(hiddenCards(30, 30)).toBe(0);
    expect(hiddenCards(undefined, 30)).toBe(0);
  });
});

describe("Runs in: automation run chats", () => {
  it("hides chats that are runs of an automation, also when the prompt has templates", () => {
    const isRun = automationRunMatcher([
      "Proactive check ({{now}}). Look at the current workspace",
      "Summarise the repository.",
      "{{payload}}",
      "Hi {{now}}",
    ]);
    expect(isRun("Proactive check (2030-01-02 09:00). Look at the current wo")).toBe(true);
    expect(isRun("Summarise the repository.")).toBe(true);
    expect(isRun("  Summarise the repository. ")).toBe(true);
    // a prompt that is only a template, or too short before it, hides nothing
    expect(isRun("Hi there, about the release")).toBe(false);
    expect(isRun("My own chat")).toBe(false);
  });
  it("cuts long prompts at 60 characters like the server", () => {
    const long = "x".repeat(80);
    expect(automationRunMatcher([long])("x".repeat(60))).toBe(true);
  });
});

describe("the \"already running\" note (S2-140)", () => {
  const board = (running: { jobId?: string; runningAtMs?: number | null }[], scheduled: { jobId?: string; runningAtMs?: number | null }[] = []) => ({
    columns: { scheduled, running, done: [], failed: [] },
  });
  it("tells whether a job still runs", () => {
    expect(jobRunning(board([{ jobId: "a" }]), "a")).toBe(true);
    expect(jobRunning(board([], [{ jobId: "a", runningAtMs: 5 }]), "a")).toBe(true);
    expect(jobRunning(board([], [{ jobId: "a", runningAtMs: null }]), "a")).toBe(false);
    expect(jobRunning(board([{ jobId: "b" }]), "a")).toBe(false);
  });
  it("goes away once its job is no longer running, and other notes stay", () => {
    const note = { tone: "danger", text: "already running", whileRunning: "a" };
    expect(noticeAfterLoad(note, board([{ jobId: "a" }]))).toBe(note);
    expect(noticeAfterLoad(note, board([]))).toBeNull();
    const other = { tone: "danger", text: "outside active hours" };
    expect(noticeAfterLoad(other, board([]))).toBe(other);
    expect(noticeAfterLoad(null, board([]))).toBeNull();
  });
});
