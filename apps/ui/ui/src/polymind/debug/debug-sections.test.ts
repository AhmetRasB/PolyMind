import { describe, expect, it } from "vitest";
import { parseDebugSnapshot } from "./debug-snapshot.ts";

describe("debug snapshot with failed requests", () => {
  it("keeps error rows as plain objects (the page reads their fields directly)", () => {
    const snapshot = parseDebugSnapshot({
      ts: 1,
      logs: { captureInstalled: true, buffered: 1, capacity: 5, dropped: 0, levels: {} },
      rpc: {
        calls: 3,
        failed: 1,
        tracked: true,
        errors: [{ ts: 2, method: "polymind.channels.save", code: "INVALID_REQUEST", message: "bad" }],
        unknownMethods: [{ method: "x.y", count: 2, firstAt: 1, lastAt: 2 }],
      },
      readOnlyMethods: ["health"],
    });
    expect(snapshot?.rpc.errors[0]?.method).toBe("polymind.channels.save");
    expect(typeof snapshot?.rpc.errors[0]).toBe("object");
    expect(snapshot?.rpc.unknownMethods[0]?.count).toBe(2);
  });
});
