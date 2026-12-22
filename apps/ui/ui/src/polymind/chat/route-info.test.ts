import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { groupRoute, routeNoteText, routeNoteTitle } from "./route-info.ts";

const route = {
  requested: "a/x",
  answered: "b/y",
  reasonCode: "rate_limit",
  reason: "server reason",
  message: "b/y is answering",
};

describe("groupRoute", () => {
  it("names the model of the last answer that came from a fallback", () => {
    expect(
      groupRoute([{ message: { role: "assistant" } }, { message: { role: "assistant", polymindRoute: route } }]),
    ).toEqual({
      answered: "b/y",
      requested: "a/x",
      reasonCode: "rate_limit",
      reason: "server reason",
      message: "b/y is answering",
    });
  });

  it("is null when no answer reports a route", () => {
    expect(groupRoute([{ message: { role: "assistant" } }, { message: null }])).toBeNull();
    expect(groupRoute([{ message: { polymindRoute: { answered: "  " } } }])).toBeNull();
  });
});

describe("route note text", () => {
  it("shows the answering model and the reason in the UI language", () => {
    const r = groupRoute([{ message: { polymindRoute: route } }])!;
    locale.value = "en";
    expect(routeNoteText(r)).toBe("Answered by b/y · rate limited");
    expect(routeNoteTitle(r)).toBe("a/x was skipped because it hit a rate limit or its quota.");
    locale.value = "tr";
    expect(routeNoteText(r)).toBe("Yanıtlayan: b/y · hız sınırı");
    expect(routeNoteTitle(r)).toBe("a/x atlandı, çünkü hız sınırına ya da kotasına takıldı.");
    locale.value = "en";
  });

  it("falls back to the server text for an unknown code", () => {
    const r = groupRoute([{ message: { polymindRoute: { ...route, reasonCode: "brand_new" } } }])!;
    expect(routeNoteText(r)).toBe("Answered by b/y");
    expect(routeNoteTitle(r)).toBe("b/y is answering");
  });

  it("shows a doubled provider prefix once", () => {
    const r = groupRoute([{ message: { polymindRoute: { ...route, answered: "nvidia/nvidia/nemo" } } }])!;
    expect(routeNoteText(r)).toBe("Answered by nvidia/nemo · rate limited");
  });
});
