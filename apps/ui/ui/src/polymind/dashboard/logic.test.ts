import { describe, expect, it } from "vitest";
import { councilStatusKind, healthView, jobStatusKind, kindKey, statusKey } from "./logic.ts";

describe("dashboard helpers", () => {
  it("maps every provider health the server sends", () => {
    expect(healthView("ok")).toEqual({ label: "healthOk", kind: "ok" });
    expect(healthView("auth_error").kind).toBe("danger");
    expect(healthView("rate_limited").label).toBe("healthRate");
  });
  it("does not crash on a health value this build does not know", () => {
    expect(healthView("melted")).toEqual({ label: "healthUnknown", kind: "muted" });
    expect(healthView(null).label).toBe("healthUnknown");
    expect(healthView("toString").label).toBe("healthUnknown");
  });
  it("translates known statuses and leaves others as sent", () => {
    expect(statusKey("succeeded")).toBe("st_succeeded");
    expect(statusKey("cancelled")).toBe("st_cancelled");
    expect(statusKey("paused")).toBeNull();
    expect(statusKey(undefined)).toBeNull();
  });
  it("picks badge kinds", () => {
    expect(jobStatusKind("queued")).toBe("running");
    expect(jobStatusKind("failed")).toBe("danger");
    expect(jobStatusKind("cancelled")).toBe("muted");
    expect(councilStatusKind("completed")).toBe("ok");
    expect(councilStatusKind("failed")).toBe("danger");
  });
  it("knows the studio kinds", () => {
    expect(kindKey("transcription")).toBe("k_transcription");
    expect(kindKey("3d")).toBeNull();
  });
});
