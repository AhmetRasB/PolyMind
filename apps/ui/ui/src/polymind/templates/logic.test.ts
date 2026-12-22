import { describe, expect, it } from "vitest";
import { draftOf, draftProblem, emptyDraft, errorCode, errorKey, expectsInput, problemKey, startParams, type Template } from "./logic.ts";
import { tt } from "./strings.ts";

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

  it("opens a prompt that ends with a colon in the message box instead of sending it", () => {
    expect(expectsInput("Summarize this text:")).toBe(true);
    expect(expectsInput("Metin：  ")).toBe(true);
    expect(expectsInput("Review it")).toBe(false);
    expect(startParams({ ...base, prompt: "Summarize this text:" })).not.toHaveProperty("message");
    expect(expectsInput(tt("s4Prompt"))).toBe(true);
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

describe("gateway codes", () => {
  it("words import problems by code", () => {
    expect(problemKey("limit")).toBe("probLimit");
    expect(problemKey("name_required")).toBe("probName");
    expect(problemKey("prompt_required")).toBe("probPrompt");
    expect(problemKey("bad_model")).toBe("probModel");
    expect(problemKey("something_new")).toBe("probInvalid");
    expect(tt(problemKey("limit"), { i: 3, limit: 200 })).toBe("#3: the limit of 200 templates is reached");
  });
  it("reads the detail code of a failed call", () => {
    expect(errorCode({ details: { code: "not_json" } })).toBe("not_json");
    expect(errorCode(new Error("x"))).toBeNull();
    expect(errorCode(null)).toBeNull();
    expect(errorKey("not_json")).toBe("errNotJson");
    expect(errorKey("not_export")).toBe("errNotExport");
    expect(errorKey("no_templates")).toBe("errNoTemplates");
    expect(errorKey("bad_model")).toBe("errBadModel");
    expect(errorKey("not_found")).toBe("errNotFound");
    expect(errorKey("name_required")).toBe("needName");
    expect(errorKey("prompt_required")).toBe("needPrompt");
    expect(errorKey(null)).toBeNull();
    expect(errorKey("OTHER")).toBeNull();
  });
});
