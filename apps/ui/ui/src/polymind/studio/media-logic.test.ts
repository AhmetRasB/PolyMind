import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { ps, type StudioKey } from "./i18n.ts";
import {
  cancelCall,
  clampDuration,
  effectiveOption,
  fillDefaultPicks,
  generatePlan,
  isDeletedJobEvent,
  isInterruptedJobError,
  jobErrorReason,
  languageName,
  languageOptions,
  listsSummaryJobs,
  mediaRequestErrorCode,
  mergeJobLists,
  mergeJobSnapshot,
  newerJob,
  prependJobs,
  promptFor,
  queueJobs,
  retryParams,
  runnablePicks,
  summaryJobEvent,
  withSummaryProgress,
  withPrompt,
  sizeRequests,
} from "./media-logic.ts";

const models = [
  { id: "pollinations/sana", kind: "image", needsKey: false },
  { id: "fal/flux", kind: "image", needsKey: true },
  { id: "edge/tts", kind: "speech", needsKey: false },
];

describe("runnablePicks", () => {
  it("drops models that need a key, are gone or belong to another kind", () => {
    expect(runnablePicks(["pollinations/sana", "fal/flux", "gone/model", "edge/tts"], models, "image")).toEqual([
      "pollinations/sana",
    ]);
    expect(runnablePicks(["fal/flux"], models, "image")).toEqual([]);
    expect(runnablePicks(["edge/tts", "edge/tts"], models, "speech")).toEqual(["edge/tts"]);
  });
});

describe("effectiveOption", () => {
  it("keeps a choice the list still offers and falls back to the first option otherwise", () => {
    expect(effectiveOption("512x512", ["1024x1024", "512x512"])).toBe("512x512");
    expect(effectiveOption("768x768", ["1024x1024", "512x512"])).toBe("1024x1024");
    expect(effectiveOption(undefined, ["1024x1024"])).toBe("1024x1024");
    expect(effectiveOption("x", [])).toBeUndefined();
  });
});

describe("clampDuration", () => {
  it("sends whole seconds between 1 and 600", () => {
    expect(clampDuration(Number(""))).toBe(5);
    expect(clampDuration(Number.NaN)).toBe(5);
    expect(clampDuration(-3)).toBe(5);
    expect(clampDuration(0.4)).toBe(1);
    expect(clampDuration(12.6)).toBe(13);
    expect(clampDuration(100000)).toBe(600);
  });
});

describe("job list merging", () => {
  const job = (id: string, status: string) => ({ id, status });
  it("never moves a job back to an earlier state", () => {
    expect(newerJob(job("a", "failed"), job("a", "queued")).status).toBe("failed");
    expect(newerJob(job("a", "running"), job("a", "queued")).status).toBe("running");
    expect(newerJob(job("a", "queued"), job("a", "running")).status).toBe("running");
    expect(newerJob(job("a", "running"), job("a", "succeeded")).status).toBe("succeeded");
    expect(newerJob(undefined, job("a", "queued")).status).toBe("queued");
  });
  it("keeps a failure event that arrived before the generate answer", () => {
    const prev = [job("new", "failed"), job("old", "succeeded")];
    expect(prependJobs(prev, [job("new", "queued"), job("other", "queued")])).toEqual([
      job("new", "failed"),
      job("other", "queued"),
      job("old", "succeeded"),
    ]);
  });
  it("takes the server list but keeps newer states from events", () => {
    const prev = [job("a", "succeeded"), job("gone", "running")];
    expect(mergeJobSnapshot(prev, [job("a", "running"), job("b", "queued")])).toEqual([
      job("a", "succeeded"),
      job("b", "queued"),
    ]);
  });
});

describe("isInterruptedJobError", () => {
  it("recognises the server's interrupted message only", () => {
    expect(isInterruptedJobError("interrupted (the app was closed while this job was running)")).toBe(true);
    expect(isInterruptedJobError("HTTP 500")).toBe(false);
    expect(isInterruptedJobError(null)).toBe(false);
  });
});

describe("fillDefaultPicks", () => {
  const all = [
    { id: "fal/flux", kind: "image", needsKey: false },
    { id: "pollinations/sana", kind: "image", needsKey: false },
    { id: "eleven/tts", kind: "speech", needsKey: true },
    { id: "edge/tts", kind: "speech", needsKey: false },
  ];
  const none = { image: [] as string[], speech: [] as string[], video: [] as string[] };
  it("prefers the server's default image model and else the first usable one", () => {
    expect(fillDefaultPicks(none, ["image", "speech"], all, "pollinations/sana")).toEqual({
      image: ["pollinations/sana"],
      speech: ["edge/tts"],
      video: [],
    });
    expect(fillDefaultPicks(none, ["image"], all).image).toEqual(["fal/flux"]);
  });
  it("leaves existing picks and types without a usable model alone", () => {
    const picked = { ...none, image: ["fal/flux"] };
    expect(fillDefaultPicks(picked, ["image", "video"], all, "pollinations/sana")).toBe(picked);
  });
});

describe("media error texts", () => {
  it("reads only known refusal codes", () => {
    expect(mediaRequestErrorCode({ details: { code: "input_is_folder" } })).toBe("input_is_folder");
    // pm-media refuses a silent WAV before upload (check_input_file)
    expect(mediaRequestErrorCode({ details: { code: "no_speech" } })).toBe("no_speech");
    for (const code of ["input_not_image", "bad_count", "bad_size"]) {
      expect(mediaRequestErrorCode({ details: { code } })).toBe(code);
      expect(ps(`media.err.${code}` as StudioKey)).not.toContain("media.err");
    }
    expect(mediaRequestErrorCode({ details: { code: "something_else" } })).toBeNull();
    expect(mediaRequestErrorCode(new Error("x"))).toBeNull();
    expect(mediaRequestErrorCode(null)).toBeNull();
  });
  it("maps the server's job errors to a reason", () => {
    expect(jobErrorReason("interrupted (the app was closed while this job was running)")).toBe("interrupted");
    expect(jobErrorReason("unsupported: demo: this model needs the network")).toBe("demo");
    expect(jobErrorReason("timed out after 3 min")).toBe("timeout");
    expect(jobErrorReason("provider returned no output")).toBe("noOutput");
    expect(jobErrorReason("authentication failed: needs API key for fal.ai")).toBe("auth");
    expect(jobErrorReason("rate limited: slow down")).toBe("limit");
    expect(jobErrorReason("server error (503): busy")).toBe("server");
    expect(jobErrorReason("bad request: nope")).toBe("refused");
    expect(jobErrorReason("something new")).toBeNull();
    expect(jobErrorReason(null)).toBeNull();
  });
});

describe("per-type prompts", () => {
  it("keeps each type's own prompt when the selection changes", () => {
    type K = "image" | "speech" | "transcription" | "music";
    let prompts = withPrompt<K>({}, ["image"], "a red fox");
    expect(promptFor(prompts, ["speech"])).toBe("");
    prompts = withPrompt(prompts, ["speech"], "Merhaba");
    expect(promptFor(prompts, ["image"])).toBe("a red fox");
    expect(promptFor(prompts, ["speech"])).toBe("Merhaba");
    // several types at once share what is typed; a transcription takes no prompt
    prompts = withPrompt(prompts, ["transcription", "image", "music"], "rain");
    expect(prompts).toEqual({ image: "rain", speech: "Merhaba", music: "rain" });
    expect(promptFor(prompts, ["transcription", "speech"])).toBe("Merhaba");
    expect(promptFor(prompts, ["transcription"])).toBe("");
  });
});

describe("generatePlan", () => {
  it("starts the types that can run and names the others without blocking them", () => {
    const list = [...models, { id: "fal/video", kind: "video", needsKey: true }];
    const plan = generatePlan(["image", "video", "speech"], { image: ["pollinations/sana"], video: [], speech: [] }, list);
    expect(plan).toEqual({ run: ["image"], blocked: ["video"], unpicked: ["speech"] });
  });
});

describe("languages", () => {
  it("offers the common languages for any-language models and a model's own list otherwise", () => {
    expect(languageOptions([{ languages: ["*"] }]).slice(0, 2)).toEqual(["tr", "en"]);
    expect(languageOptions([{ languages: null }])).toContain("de");
    expect(languageOptions([{ languages: ["EN", "sw"] }])).toEqual(["en", "sw"]);
    expect(languageOptions([])).toEqual([]);
  });
  it("names a language in the UI language", () => {
    expect(languageName("tr", "tr")).toBe("Türkçe");
    expect(languageName("tr", "en")).toBe("Turkish");
  });
});

describe("retry and delete", () => {
  it("runs a job again with its own type, model and prompt or file", () => {
    expect(retryParams({ kind: "image", model: "pollinations/sana", prompt: "a cat" })).toEqual({
      kind: "image",
      models: ["pollinations/sana"],
      prompt: "a cat",
    });
    expect(retryParams({ kind: "transcription", model: "groq/whisper", prompt: "/tmp/a.mp3" })).toEqual({
      kind: "transcription",
      models: ["groq/whisper"],
      prompt: "",
      inputPath: "/tmp/a.mp3",
    });
  });
  it("tells a deleted-job event from a normal one", () => {
    expect(isDeletedJobEvent({ id: "j1", deleted: true })).toBe(true);
    expect(isDeletedJobEvent({ id: "j1", status: "succeeded" })).toBe(false);
  });
});

describe("meeting summaries in the job list (S2-155)", () => {
  const image = (id: string, createdAt: number, status = "succeeded") => ({ id, kind: "image", status, createdAt });
  const summary = (id: string, createdAt: number, status = "running") => ({ id, kind: "summary", status, createdAt, meetingId: `m-${id}`, progress: null });

  it("puts both kinds in one list, newest first", () => {
    const list = mergeJobLists<{ id: string; kind: string; status: string; createdAt: number }>([image("c", 30), image("a", 10)], [summary("d", 40), summary("b", 20)]);
    expect(list.map((j) => j.id)).toEqual(["d", "c", "b", "a"]);
    expect(mergeJobLists([image("c", 30)], []).map((j) => j.id)).toEqual(["c"]);
  });

  it("shows running jobs before ended ones in the queue, and no finished ones", () => {
    const failed = Array.from({ length: 5 }, (_, i) => summary(`f${i}`, 100 - i, "failed"));
    const list = [...failed, image("done", 50), image("run", 10, "running"), image("wait", 5, "queued")];
    expect(queueJobs(list, 3).map((j) => j.id)).toEqual(["run", "wait", "f0"]);
  });

  it("reads the list again on summary events and when a meeting is deleted", () => {
    const ev = (more: Record<string, unknown>) => summaryJobEvent({ meetingId: "m1", ...more });
    expect(ev({ kind: "summary", state: "running", part: 3, parts: 4 })).toEqual({ meetingId: "m1", progress: 0.5 });
    // one model call: how far it is, is not known
    expect(ev({ kind: "summary", state: "running", part: 1, parts: 1 })).toEqual({ meetingId: "m1", progress: null });
    expect(ev({ kind: "summary", state: "done", part: 0, parts: 0 })).toEqual({ meetingId: "m1", progress: null });
    expect(ev({ kind: "changed", reason: "deleted" })).toEqual({ meetingId: "m1", progress: null });
    expect(ev({ kind: "changed", reason: "updated" })).toBeNull();
    expect(summaryJobEvent({ kind: "summary", state: "done" })).toBeNull();
  });

  it("gives a running summary the progress of its events", () => {
    const [run, ended, media] = withSummaryProgress<{ id: string; kind: string; status: string; createdAt: number; meetingId?: string; progress?: number | null }>([summary("a", 1), summary("b", 2, "failed"), image("c", 3, "running")], { "m-a": 0.5, "m-b": 0.9 });
    expect(run?.progress).toBe(0.5);
    expect(ended?.progress).toBeNull();
    expect(media).toEqual(image("c", 3, "running"));
  });

  it("stops a summary by its meeting and a media job by its id", () => {
    expect(cancelCall({ id: "j1", kind: "summary", meetingId: "m1" })).toEqual(["polymind.meetings.cancelSummary", { id: "m1" }]);
    expect(cancelCall({ id: "j2", kind: "image" })).toEqual(["polymind.media.cancel", { jobId: "j2" }]);
  });

  it("asks only a server that knows the list", () => {
    expect(listsSummaryJobs(["polymind.media.jobs", "polymind.meetings.jobs"])).toBe(true);
    expect(listsSummaryJobs(["polymind.media.jobs"])).toBe(false);
    expect(listsSummaryJobs(undefined)).toBe(false);
  });

  it("names the kind, the missing model and the details in both languages", () => {
    const texts = () => (["media.summary", "media.modelAuto", "media.openMeeting", "media.jobErr.details"] as const).map((k) => ps(k));
    expect(texts()).toEqual(["Summary", "Automatic choice", "Open meeting", "Technical details"]);
    locale.value = "tr";
    expect(texts()).toEqual(["Özet", "Otomatik seçim", "Toplantıyı aç", "Teknik ayrıntı"]);
    locale.value = "en";
  });

  it("is what the panel uses", () => {
    const panel = readFileSync(new URL("./media-panel.tsx", import.meta.url), "utf8");
    expect(panel).toContain('gw.call<{ jobs: Job[] }>("polymind.meetings.jobs"');
    expect(panel).toContain('event === "polymind.meetings.event" ? summaryJobEvent(payload) : null');
    expect(panel).toContain("mergeJobLists(jobs(), withSummaryProgress(summaries(), summaryProgress()))");
    expect(panel).toContain("gw.call(...cancelCall(job))");
  });
});

describe("sizeRequests (S1-44)", () => {
  const models = [
    { id: "sana", sizes: ["1024x1024", "1024x768"] },
    { id: "flux", sizes: ["1024x1024", "768x1344"] },
    { id: "pollen", sizes: ["512x512"] },
    { id: "nosize", sizes: [] },
  ];
  it("each model receives a size it lists", () => {
    const calls = sizeRequests(["sana", "flux", "pollen", "nosize"], models, "1024x768");
    expect(calls).toEqual([
      { models: ["sana"], size: "1024x768" },
      { models: ["flux"], size: "1024x1024" },
      { models: ["pollen"], size: "512x512" },
      { models: ["nosize"] },
    ]);
    for (const c of calls) {
      for (const id of c.models) {
        const listed = models.find((m) => m.id === id)!.sizes;
        expect(c.size === undefined ? listed.length === 0 : listed.includes(c.size)).toBe(true);
      }
    }
  });
  it("models that share the chosen size share one call", () => {
    expect(sizeRequests(["sana", "flux"], models, "1024x1024")).toEqual([{ models: ["sana", "flux"], size: "1024x1024" }]);
  });
  it("no choice: each model's first size", () => {
    expect(sizeRequests(["flux", "pollen"], models, undefined)).toEqual([
      { models: ["flux"], size: "1024x1024" },
      { models: ["pollen"], size: "512x512" },
    ]);
  });
});
