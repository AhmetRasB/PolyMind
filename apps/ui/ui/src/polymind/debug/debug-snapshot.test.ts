import { describe, expect, it } from "vitest";
import { parseDebugSnapshot } from "./debug-snapshot.ts";

const good = {
  ts: 5,
  logs: { captureInstalled: true, buffered: 3, capacity: 5000, dropped: 0, levels: { info: 3 } },
  rpc: {
    calls: 10,
    failed: 2,
    tracked: true,
    errors: [{ ts: 1, method: "x.y", code: "INVALID_REQUEST", message: "boom" }],
    unknownMethods: [{ method: "x.y", count: 2, firstAt: 1, lastAt: 2 }],
  },
  readOnlyMethods: ["status", "logs.tail", 7],
};

describe("parseDebugSnapshot", () => {
  it("reads a server answer", () => {
    const s = parseDebugSnapshot(good);
    expect(s?.logs.captureInstalled).toBe(true);
    expect(s?.rpc.errors).toHaveLength(1);
    expect(s?.rpc.unknownMethods[0]?.count).toBe(2);
  });
  it("keeps only method names from the read-only list", () => {
    expect(parseDebugSnapshot(good)?.readOnlyMethods).toEqual(["status", "logs.tail"]);
  });
  it("refuses an older server's answer or junk instead of showing half a page", () => {
    expect(parseDebugSnapshot(null)).toBeNull();
    expect(parseDebugSnapshot("x")).toBeNull();
    expect(parseDebugSnapshot({ ts: 1 })).toBeNull();
    expect(parseDebugSnapshot({ ...good, readOnlyMethods: "status" })).toBeNull();
  });
  it("falls back to zeros and empty lists for missing fields", () => {
    const s = parseDebugSnapshot({ logs: {}, rpc: {}, readOnlyMethods: [] });
    expect(s?.rpc).toEqual({ calls: 0, failed: 0, tracked: false, errors: [], unknownMethods: [] });
    expect(s?.logs.capacity).toBe(0);
  });
});

describe("parseDebugSnapshot with malformed rows", () => {
  it("drops non-object rows and coerces fields to the types the page renders", () => {
    const s = parseDebugSnapshot({
      logs: { levels: { error: "3", warn: null, info: 2 } },
      rpc: {
        errors: [null, "x", { ts: "7", method: 5, code: null, message: { nested: true } }],
        unknownMethods: [{ method: "" }, { count: 1 }, { method: "a.b", count: "2" }, 4],
      },
      readOnlyMethods: [],
    });
    expect(s?.rpc.errors).toEqual([{ ts: 7, method: "5", code: "", message: "[object Object]" }]);
    expect(s?.rpc.unknownMethods).toEqual([{ method: "a.b", count: 2, firstAt: 0, lastAt: 0 }]);
    expect(s?.logs.levels).toEqual({ error: 3, warn: 0, info: 2 });
  });
  it("refuses logs or rpc that are not objects", () => {
    expect(parseDebugSnapshot({ logs: [], rpc: {}, readOnlyMethods: [] })).toBeNull();
    expect(parseDebugSnapshot({ logs: {}, rpc: "x", readOnlyMethods: [] })).toBeNull();
  });
});
