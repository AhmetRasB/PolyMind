import { describe, expect, it } from "vitest";
import { draftOf, draftProblem, emptyDraft, startParams, type Template } from "./logic.ts";

const base: Template = {
  id: "t1",
  name: "Review",
  description: "",
  prompt: "Review it",
  model: "groq/llama-3.3-70b",
  mode: "plan",
  projectId: "p1",
  createdAt: 1,
  updatedAt: 1,
};

describe("templates logic", () => {
  it("starts a chat with the template's model, mode and project", () => {
    expect(startParams(base)).toEqual({ label: "Review", message: "Review it", model: "groq/llama-3.3-70b", permissionMode: "read-only", projectId: "p1" });
  });

  it("leaves automatic model, act mode and removed projects out", () => {
    expect(startParams({ ...base, model: "", mode: "act", projectMissing: true })).toEqual({ label: "Review", message: "Review it" });
    expect(startParams({ ...base, model: "auto", mode: "act", projectId: null })).toEqual({ label: "Review", message: "Review it" });
  });

  it("validates drafts", () => {
    expect(draftProblem(emptyDraft())).toBe("needName");
    expect(draftProblem({ ...emptyDraft(), name: "x" })).toBe("needPrompt");
    expect(draftProblem({ ...emptyDraft(), name: "x", prompt: " y " })).toBeNull();
  });

  it("drops a removed project when editing", () => {
    expect(draftOf({ ...base, projectMissing: true }).projectId).toBe("");
    expect(draftOf(base).projectId).toBe("p1");
  });
});
