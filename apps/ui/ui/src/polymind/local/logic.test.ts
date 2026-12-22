import { describe, expect, it } from "vitest";
import {
  activeJobIds,
  customIdTaken,
  downloadBlock,
  dropVanishedJobs,
  formatEtaUnits,
  formatNumber,
  installReasonKey,
  localErrorKey,
  mergeServerJobs,
  mergeTiers,
  phaseKey,
  sizeParts,
} from "./logic.ts";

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

describe("mergeServerJobs", () => {
  it("adds jobs started elsewhere, drops vanished ones, keeps local state", () => {
    const list = [
      { id: "a", status: "running", n: 1 },
      { id: "b", status: "running", n: 1 },
    ];
    const out = mergeServerJobs(list, ["a", "b"], [{ id: "b", status: "running", n: 0 }, { id: "c", status: "running", n: 0 }], new Set());
    expect(out.map((j) => j.id)).toEqual(["b", "c"]);
    // our newer progress for b is not replaced by the gateway's older snapshot
    expect(out[0]?.n).toBe(1);
  });
  it("never brings back a job that already finished here", () => {
    const list = [{ id: "a", status: "done" }];
    expect(mergeServerJobs(list, [], [{ id: "a", status: "running" }], new Set(["a"]))).toEqual(list);
    expect(mergeServerJobs([], [], [{ id: "a", status: "running" }], new Set(["a"]))).toEqual([]);
  });
  it("returns the same array when nothing changes", () => {
    const list = [{ id: "a", status: "running" }];
    expect(mergeServerJobs(list, ["a"], [{ id: "a", status: "running" }], new Set())).toBe(list);
  });
});

describe("phaseKey", () => {
  it("labels the phases the gateway reports and hides the rest", () => {
    expect(phaseKey("manifest")).toBe("phManifest");
    expect(phaseKey("verify")).toBe("phVerify");
    expect(phaseKey("finalize")).toBe("phFinalize");
    expect(phaseKey("download")).toBeNull();
    expect(phaseKey("info")).toBeNull();
    expect(phaseKey(undefined)).toBeNull();
  });
});

describe("formatEtaUnits", () => {
  const u = { h: "h", m: "m", s: "s" };
  it("formats seconds, minutes and hours", () => {
    expect(formatEtaUnits(42, u)).toBe("42s");
    expect(formatEtaUnits(200, u)).toBe("3m 20s");
    expect(formatEtaUnits(3900, u)).toBe("1h 5m");
  });
  it("never shows 60 minutes or fractional seconds", () => {
    expect(formatEtaUnits(7170, u)).toBe("2h 0m");
    expect(formatEtaUnits(59.6, u)).toBe("1m 0s");
    expect(formatEtaUnits(61.4, u)).toBe("1m 1s");
  });
  it("is safe for bad input", () => {
    expect(formatEtaUnits(-5, u)).toBe("0s");
    expect(formatEtaUnits(Number.NaN, u)).toBe("0s");
  });
  it("uses the given units", () => {
    expect(formatEtaUnits(3900, { h: " sa", m: " dk", s: " sn" })).toBe("1 sa 5 dk");
  });
});

describe("localErrorKey", () => {
  it("maps the gateway's English messages", () => {
    expect(localErrorKey("Ollama did not answer within 25 s")).toEqual({ key: "errOllamaTimeout", params: { n: "25" } });
    expect(localErrorKey("download stalled (no data for 300 s)")).toEqual({ key: "errStalled", params: { n: "300" } });
    expect(localErrorKey("lms get exited with code 3")?.params).toEqual({ code: "3" });
    expect(localErrorKey("the installer exited with code -1")).toEqual({ key: "errInstallerExit", params: { code: "-1" } });
    expect(localErrorKey("LM Studio is not installed")).toEqual({ key: "errNotInstalled", params: { name: "LM Studio" } });
    expect(localErrorKey("Ollama is already installed")?.key).toBe("errAlreadyInstalled");
    expect(localErrorKey("qwen3:8b is already downloading")).toEqual({ key: "errAlreadyDownloading", params: { model: "qwen3:8b" } });
    expect(localErrorKey("not connected")?.key).toBe("errNotConnected");
    expect(localErrorKey("numCtx must be between 2048 and 1048576")).toEqual({ key: "errNumCtx", params: { min: "2048", max: "1048576" } });
  });
  it("handles the prefixes job errors carry", () => {
    expect(localErrorKey("unsupported: Ollama at 10.0.0.5:11434 runs on another machine; start it there")).toEqual({
      key: "errRemoteOllama",
      params: { host: "10.0.0.5:11434" },
    });
    expect(localErrorKey("invalid: invalid model name: x y")?.key).toBe("errInvalidModel");
    expect(localErrorKey("unsupported: LM Studio models are deleted in the LM Studio app (My Models)")?.key).toBe("errLmsDeleteInApp");
  });
  it("keeps the URL whole and the detail separate", () => {
    expect(localErrorKey("cannot reach Ollama at http://127.0.0.1:11434: error sending request")).toEqual({
      key: "errCannotReachAt",
      params: { url: "http://127.0.0.1:11434", detail: "error sending request" },
    });
    expect(localErrorKey("cannot start C:\\Program Files\\Ollama\\ollama.exe: access denied")).toEqual({
      key: "errCannotStart",
      params: { program: "C:\\Program Files\\Ollama\\ollama.exe", detail: "access denied" },
    });
    expect(localErrorKey("ollama serve exited early (exit status: 1)")).toEqual({ key: "errServeExited", params: { detail: "exit status: 1" } });
  });
  it("leaves unknown or empty messages alone", () => {
    expect(localErrorKey("something new happened")).toBeNull();
    expect(localErrorKey("")).toBeNull();
    expect(localErrorKey(null)).toBeNull();
    // a model id that merely contains a word must not be mistaken for "cancelled"
    expect(localErrorKey("cancelled-model failed")).toBeNull();
  });
});

describe("QA re6 fixes", () => {
  it("maps connection loss, approval expiry and the custom-server refusals", () => {
    expect(localErrorKey("gateway not connected")?.key).toBe("errNotConnected");
    expect(localErrorKey("not connected")?.key).toBe("errNotConnected");
    expect(localErrorKey("the approval request expired")?.key).toBe("errApprovalExpired");
    expect(localErrorKey("'groq' is a built-in provider id; pick another id")).toEqual({ key: "errBuiltinId", params: { id: "groq" } });
    expect(localErrorKey("id may only contain letters, digits, '-', '_' and '.'")?.key).toBe("errBadId");
    expect(localErrorKey("baseUrl must start with http:// or https://")?.key).toBe("errBadUrl");
    expect(localErrorKey("that does not look like an API key (no spaces or line breaks allowed)")?.key).toBe("errBadKey");
  });
  it("formats numbers in the UI language", () => {
    expect(formatNumber(18.7, "tr-TR")).toBe("18,7");
    expect(formatNumber(18.7, "en-US")).toBe("18.7");
    expect(formatNumber(6, "tr-TR")).toBe("6");
  });
  it("shows tiny downloads in MB instead of 0 GB", () => {
    expect(sizeParts(0.046)).toEqual({ value: 46, unit: "MB", digits: 0 });
    expect(sizeParts(18.66)).toEqual({ value: 18.7, unit: "GB", digits: 1 });
  });
  it("finds an existing custom server id, ignoring built-ins and case", () => {
    const list = [{ id: "lan-box", builtin: false }, { id: "groq", builtin: true }];
    expect(customIdTaken("LAN-box", list)).toBe(true);
    expect(customIdTaken("groq", list)).toBe(false);
    expect(customIdTaken("new", list)).toBe(false);
    expect(customIdTaken("  ", list)).toBe(false);
  });
});
