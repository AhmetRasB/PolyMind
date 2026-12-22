import { describe, expect, it } from "vitest";
import { groupRoute } from "./route-info.ts";

describe("groupRoute", () => {
  it("names the model of the last answer that came from a fallback", () => {
    const route = { requested: "a/x", answered: "b/y", reasonCode: "rate_limit", reason: "r", message: "b/y is answering" };
    expect(groupRoute([{ message: { role: "assistant" } }, { message: { role: "assistant", polymindRoute: route } }])).toEqual({
      answered: "b/y",
      message: "b/y is answering",
    });
  });
  it("is null when no answer reports a route", () => {
    expect(groupRoute([{ message: { role: "assistant" } }, { message: null }])).toBeNull();
    expect(groupRoute([{ message: { polymindRoute: { answered: "  " } } }])).toBeNull();
  });
});
