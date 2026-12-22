import { describe, expect, it } from "vitest";
import {
  clampDuration,
  effectiveOption,
  fillDefaultPicks,
  isInterruptedJobError,
  mergeJobSnapshot,
  newerJob,
  prependJobs,
  runnablePicks,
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
