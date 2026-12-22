import { describe, expect, it } from "vitest";
import { gbText, mcpStateView, uptimeParts } from "./logic.ts";

describe("systems helpers", () => {
  it("maps MCP states and survives unknown ones", () => {
    expect(mcpStateView("running")).toEqual({ label: "mcpState_running", kind: "ok" });
    expect(mcpStateView("error").kind).toBe("danger");
    expect(mcpStateView("crashed").label).toBe("mcpState_stopped");
    expect(mcpStateView(null).label).toBe("mcpState_stopped");
    expect(mcpStateView("constructor").label).toBe("mcpState_stopped");
  });
  it("formats memory and reports missing values as null", () => {
    expect(gbText(16 * 1024)).toBe("16");
    expect(gbText(1536)).toBe("1.5");
    expect(gbText(null)).toBeNull();
    expect(gbText(Number.NaN)).toBeNull();
  });
  it("splits uptime into translatable parts", () => {
    expect(uptimeParts(5_000)).toEqual({ key: "uptimeSeconds", params: { s: 5 } });
    expect(uptimeParts(3 * 60_000)).toEqual({ key: "uptimeMinutes", params: { m: 3 } });
    expect(uptimeParts(2 * 3_600_000 + 60_000)).toEqual({ key: "uptimeHours", params: { h: 2, m: 1 } });
    expect(uptimeParts(86_400_000 + 3_600_000)).toEqual({ key: "uptimeDays", params: { d: 1, h: 1 } });
    expect(uptimeParts(-1)).toEqual({ key: "uptimeSeconds", params: { s: 0 } });
  });
});
