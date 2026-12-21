import { describe, expect, it } from "vitest";
import type { CronJob } from "../../lib/cron/types.ts";
import { DEFAULT_CRON_FORM } from "../../lib/cron/editor-state.ts";
import { jobToForm } from "../../lib/cron/form.ts";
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
