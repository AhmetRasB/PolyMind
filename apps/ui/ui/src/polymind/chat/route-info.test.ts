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
      fallbacks: 1,
      hops: [],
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

describe("several fallbacks (S1-35)", () => {
  const chain = {
    requested: "pa/m",
    answered: "pc/m",
    reasonCode: "rate_limit",
    reason: "server reason",
    message: "server message",
    fallbacks: 2,
    summary: "Answered by pc/m after 2 fallbacks",
    hops: [
      { from: "pa/m", to: "pb/m", reasonCode: "rate_limit", reason: "x" },
      { from: "pb/m", to: "pc/m", reasonCode: "server_error", reason: "y" },
      { from: "", to: "pc/m", reasonCode: "auth" },
    ],
  };

  it("names the answering model with the count and lists each real reason", () => {
    const r = groupRoute([{ message: { role: "assistant", polymindRoute: chain } }])!;
    expect(r.fallbacks).toBe(2);
    expect(r.hops.map((h) => h.reasonCode)).toEqual(["rate_limit", "server_error"]);
    locale.value = "en";
    expect(routeNoteText(r)).toBe("Answered by pc/m after 2 fallbacks");
    expect(routeNoteTitle(r)).toBe(
      [
        "Answered by pc/m after 2 fallbacks",
        "pa/m was skipped because it hit a rate limit or its quota.",
        "pb/m was skipped because its provider returned a server error.",
      ].join("\n"),
    );
    locale.value = "tr";
    expect(routeNoteText(r)).toBe("Yanıtlayan: pc/m (2 model atlandı)");
    expect(routeNoteTitle(r)).toContain("pb/m atlandı, çünkü sağlayıcısı bir sunucu hatası verdi.");
    locale.value = "en";
  });

  it("keeps the short note for a single switch and reads the new reason codes", () => {
    const r = groupRoute([
      { message: { polymindRoute: { ...route, reasonCode: "context_too_long", fallbacks: 1 } } },
    ])!;
    expect(routeNoteText(r)).toBe("Answered by b/y · chat too long for first choice");
    expect(routeNoteTitle(r)).toBe("a/x was skipped because the conversation is too long for it.");
  });
});
