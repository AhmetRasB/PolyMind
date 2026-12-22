import { describe, expect, it } from "vitest";
import type { UpdateState } from "../update/logic.ts";
import { archName, cpuText, diskText, gbText, mcpStateView, osName, updateLine, updateNeedsCard, uptimeParts } from "./logic.ts";
import { tsn } from "./strings.ts";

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

const idle: UpdateState = {
  current: "1.0.0", lastChecked: null, autoCheck: true, available: false, version: null, notes: null, skippedVersion: null,
  snoozedUntil: null, notify: false, phase: "idle", installVersion: null, progress: null, error: null, checkError: null,
  running: { total: 0, chat: 0, council: 0, recording: 0, automation: 0 }, updated: null,
};

describe("systems hardware lines", () => {
  it("names the operating system and survives odd values", () => {
    expect(osName("macos")).toBe("macOS");
    expect(osName("freebsd")).toBe("freebsd");
    expect(osName("constructor")).toBe("constructor");
    expect(osName(undefined)).toBe("");
  });
  it("does not print 0 threads when the core count is unknown", () => {
    expect(cpuText("Apple M3", 8)).toEqual({ key: "cpuValue", params: { name: "Apple M3", n: 8 } });
    expect(cpuText("Apple M3", null)).toEqual({ key: "cpuValueName", params: { name: "Apple M3" } });
    expect(cpuText("Tiny", 1).key).toBe("cpuValueOne");
    expect(cpuText("  ", 4).key).toBe("unknown");
    expect(cpuText(null, 4).key).toBe("unknown");
  });
  it("does not show a full disk when free space is unknown", () => {
    expect(diskText(120.4, 494.4)).toEqual({ key: "diskValue", params: { free: 120, total: 494 } });
    expect(diskText(null, 500)).toEqual({ key: "diskValueTotal", params: { total: 500 } });
    expect(diskText(10, 0).key).toBe("unknown");
    expect(diskText(10, null).key).toBe("unknown");
    expect(diskText(600, 500)).toEqual({ key: "diskValue", params: { free: 500, total: 500 } });
  });
  it("uses the singular form for one", () => {
    expect(tsn("toolsN", 1)).toBe("1 tool");
    expect(tsn("toolsN", 3)).toBe("3 tools");
    expect(tsn("modelsN", 0)).toBe("0 models");
  });
});

describe("systems update line", () => {
  it("says nothing before the store knows anything", () => {
    expect(updateLine(null)).toEqual({ kind: "none" });
    expect(updateLine(idle)).toEqual({ kind: "text", key: "updNotChecked" });
  });
  it("reports a failed check as failed, not as the latest version", () => {
    const s = { ...idle, lastChecked: 5, checkError: { code: "network", detail: "dns" } };
    expect(updateLine(s)).toEqual({ kind: "error", code: "network", detail: "dns", install: false });
  });
  it("names the new version, the up-to-date state and install phases", () => {
    expect(updateLine({ ...idle, lastChecked: 5 })).toEqual({ kind: "text", key: "updUpToDate", params: { v: "1.0.0" } });
    expect(updateLine({ ...idle, available: true, version: "1.1.0" })).toEqual({ kind: "text", key: "updAvailable", params: { v: "1.1.0" } });
    expect(updateLine({ ...idle, available: true }).kind).toBe("text");
    expect(updateLine({ ...idle, phase: "downloading", installVersion: "1.1.0" })).toEqual({ kind: "text", key: "updDownloading", params: { v: "1.1.0" } });
    expect(updateLine({ ...idle, phase: "ready", installVersion: "1.1.0" })).toEqual({ kind: "text", key: "updReady", params: { v: "1.1.0" } });
    expect(updateLine({ ...idle, phase: "restarting" })).toEqual({ kind: "text", key: "updRestarting" });
    expect(updateLine({ ...idle, phase: "failed", error: { code: "disk", detail: "" } })).toEqual({ kind: "error", code: "disk", detail: "", install: true });
    expect(updateLine({ ...idle, phase: "failed" })).toMatchObject({ kind: "error", code: "other", install: true });
  });
  it("offers the Updates card only when there is something to do there", () => {
    expect(updateNeedsCard(null)).toBe(false);
    expect(updateNeedsCard({ ...idle, lastChecked: 5 })).toBe(false);
    expect(updateNeedsCard({ ...idle, available: true, version: "1.1.0" })).toBe(true);
    expect(updateNeedsCard({ ...idle, phase: "ready" })).toBe(true);
  });
});

describe("architecture and Turkish sizes", () => {
  it("names the processor architecture the way people know it", () => {
    expect(archName("aarch64", "macos")).toBe("Apple silicon");
    expect(archName("x86_64", "macos")).toBe("Intel");
    expect(archName("x86_64", "windows")).toBe("x64");
    expect(archName("aarch64", "linux")).toBe("arm64");
    expect(archName("riscv64", "linux")).toBe("riscv64");
    expect(archName(null)).toBe("");
  });

  it("writes gigabytes with a decimal comma in Turkish", () => {
    expect(gbText(1536, "tr")).toBe("1,5");
    expect(gbText(1536)).toBe("1.5");
  });
});
