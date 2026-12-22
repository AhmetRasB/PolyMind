import { describe, expect, it } from "vitest";
import { LOCAL_NODE_ID, selfMarkerFor, selfMarkerLabel } from "./self-marker.ts";

describe("selfMarkerFor", () => {
  it("marks the backend's single node as this computer", () => {
    expect(selfMarkerFor(LOCAL_NODE_ID, null)).toBe("computer");
    expect(selfMarkerFor("this-computer", "abc")).toBe("computer");
  });

  it("marks the connected screen whose id is this screen's instance id", () => {
    expect(selfMarkerFor("inst-1", "inst-1")).toBe("screen");
    expect(selfMarkerFor("INST-1", " inst-1 ")).toBe("screen");
  });

  it("leaves other screens and unknown ids unmarked", () => {
    expect(selfMarkerFor("inst-2", "inst-1")).toBeNull();
    expect(selfMarkerFor("inst-2", undefined)).toBeNull();
    expect(selfMarkerFor("", "")).toBeNull();
  });

  it("has a label for each marker", () => {
    expect(selfMarkerLabel("computer")).toBeTruthy();
    expect(selfMarkerLabel("screen")).not.toBe(selfMarkerLabel("computer"));
  });
});
