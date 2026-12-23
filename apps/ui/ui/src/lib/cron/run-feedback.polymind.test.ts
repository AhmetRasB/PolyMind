// S2-140: the "This automation is already running." notice goes away once that run finishes.
import { describe, expect, it } from "vitest";
import { createMethodRequest, createStateWithRequest } from "./cron.test-support.ts";
import { getCronFeedback, runCronJob } from "./index.ts";
import { clearFinishedRunNotice } from "./run-feedback.ts";

const job = { id: "job-1", name: "Nightly" };

describe('the "already running" notice (S2-140)', () => {
  it("is shown for an already-running job and dropped when its run finishes", async () => {
    const request = createMethodRequest({
      "cron.run": { ok: true, ran: false, reason: "already-running" },
    });
    const state = createStateWithRequest(request, { cronJobs: [job] as never });
    await runCronJob(state, job.id);
    expect(getCronFeedback(state, "cronNotice")).toContain("already running");
    expect(state.cronActionFeedback.get(job.id)?.whileRunning).toBe(true);

    // another job's run ending, or a run starting, leaves it alone
    expect(clearFinishedRunNotice(state.cronActionFeedback, { action: "finished", jobId: "other" })).toBe(false);
    expect(clearFinishedRunNotice(state.cronActionFeedback, { action: "started", jobId: job.id })).toBe(false);
    expect(getCronFeedback(state, "cronNotice")).toContain("already running");

    expect(clearFinishedRunNotice(state.cronActionFeedback, { action: "finished", jobId: job.id })).toBe(true);
    expect(getCronFeedback(state, "cronNotice")).toBeNull();
  });

  it("keeps other notices and errors after a run finishes", async () => {
    const request = createMethodRequest({
      "cron.run": { ok: true, ran: false, reason: "invalid-spec" },
      "cron.runs": { entries: [], total: 0, hasMore: false },
    });
    const state = createStateWithRequest(request, { cronJobs: [job] as never });
    await runCronJob(state, job.id);
    const shown = getCronFeedback(state, "cronError");
    expect(shown).toBeTruthy();
    expect(clearFinishedRunNotice(state.cronActionFeedback, { action: "finished", jobId: job.id })).toBe(false);
    expect(getCronFeedback(state, "cronError")).toBe(shown);
    expect(clearFinishedRunNotice(state.cronActionFeedback, null)).toBe(false);
  });
});
