import { describe, expect, it } from "vitest";
import { downloadBlock, mergeTiers } from "./logic.ts";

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
