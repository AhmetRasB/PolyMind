import { describe, expect, it } from "vitest";
import { buildDailyCsv, buildSessionsCsv } from "./query.ts";
import { usageThroughputStats } from "./metrics.ts";

const session = {
  key: "agent:main:main",
  label: "Main",
  usage: {
    input: 10,
    output: 5,
    totalTokens: 15,
    totalCost: 0,
    messageCounts: { total: 2, errors: 1 },
    latency: { avgMs: 120 },
  },
};

describe("usage page has no money columns", () => {
  it("sessions CSV exports tokens, requests and latency only", () => {
    const [header, row] = buildSessionsCsv([session as never]).split("\n");
    expect(header).not.toMatch(/cost/i);
    expect(header).toContain("requests");
    expect(header).toContain("avgLatencyMs");
    expect(row).toContain("agent:main:main");
  });

  it("daily CSV exports tokens and request counts only", () => {
    const [header, row] = buildDailyCsv([
      { date: "2026-12-21", input: 4, output: 6, totalTokens: 10, requests: 3, errors: 1 } as never,
    ]).split("\n");
    expect(header).toBe("date,inputTokens,outputTokens,totalTokens,requests,failedRequests");
    expect(row).toBe("2026-12-21,4,6,10,3,1");
  });

  it("throughput is tokens per minute of answering time", () => {
    const stats = usageThroughputStats(
      { latency: { count: 1, avgMs: 1, minMs: 1, maxMs: 1, timedMs: 60_000, timedTokens: 600 } as never, dailyLatency: [] },
      [],
    );
    expect(stats).toEqual({ throughputTokensPerMin: 600 });
  });
});
