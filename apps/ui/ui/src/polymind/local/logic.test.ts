import { describe, expect, it } from "vitest";
import { activeJobIds, downloadBlock, dropVanishedJobs, installReasonKey, mergeTiers } from "./logic.ts";

describe("mergeTiers", () => {
  it("merges tiers that recommend the same model", () => {
    const m = { id: "a" };
    const rows = mergeTiers([
      { key: "fast", label: "Fast", desc: "f", id: "a", model: m },
      { key: "balanced", label: "Balanced", desc: "b", id: "a", model: m },
      { key: "best", label: "Best", desc: "x", id: "c", model: { id: "c" } },
    ]);
    expect(rows).toHaveLength(2);
    expect(rows[0]?.labels).toEqual(["Fast", "Balanced"]);
    expect(rows[1]?.labels).toEqual(["Best"]);
  });
  it("skips tiers without a known model", () => {
    expect(mergeTiers([{ key: "fast", label: "Fast", desc: "", id: "z", model: undefined }])).toEqual([]);
  });
});

describe("downloadBlock", () => {
  const ok = { fit: "gpu", diskOk: true, installed: false };
  it("explains why the button is disabled", () => {
    expect(downloadBlock(ok, true, false)).toBeNull();
    expect(downloadBlock(ok, false, false)).toBe("no_runtime");
    expect(downloadBlock({ ...ok, fit: "too_big" }, true, false)).toBe("too_big");
    expect(downloadBlock({ ...ok, diskOk: false }, true, false)).toBe("no_disk");
    expect(downloadBlock({ ...ok, installed: true }, true, false)).toBe("installed");
    expect(downloadBlock(ok, true, true)).toBe("pulling");
  });
});

describe("dropVanishedJobs", () => {
  const list = [
    { id: "a", status: "running" },
    { id: "b", status: "running" },
    { id: "c", status: "done" },
    { id: "d", status: "awaiting_approval" },
  ];
  it("removes active jobs the gateway forgot, keeps newer and finished ones", () => {
    const before = activeJobIds(list.slice(0, 3));
    expect(before).toEqual(["a", "b"]);
    const out = dropVanishedJobs(list, before, ["b"]);
    expect(out.map((j) => j.id)).toEqual(["b", "c", "d"]);
  });
  it("returns the same array when nothing vanished", () => {
    expect(dropVanishedJobs(list, ["a"], ["a"])).toBe(list);
  });
});

describe("installReasonKey", () => {
  it("maps the gateway's manual install reasons", () => {
    expect(installReasonKey("winget is not available; use the download page")).toBe("rtNoWinget");
    expect(installReasonKey("Homebrew is not installed; use the download page")).toBe("rtNoBrew");
    expect(installReasonKey("On Linux use the official install script from the download page (it needs sudo)")).toBe("rtLinuxScript");
    expect(installReasonKey("Download the installer from the official page")).toBe("rtManual");
    expect(installReasonKey(null)).toBe("rtManual");
    expect(installReasonKey("something new")).toBeNull();
  });
});
