import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n/index.ts";
import { usageSessionName } from "./helpers.ts";
import { usageSourceLabel } from "./source-label.ts";
import { usageQueryFieldOptions, usageQueryValueLabel } from "./view-query-filter.tsx";

const inLanguage = (lang: "en" | "tr") => vi.spyOn(i18n, "getLocale").mockReturnValue(lang);

describe("the source of meeting summaries on the Usage page (S2-155)", () => {
  afterEach(() => vi.restoreAllMocks());

  it("has a name in both languages; other sources stay as they are", () => {
    inLanguage("en");
    expect([usageSourceLabel("meetings"), usageSourceLabel("chat")]).toEqual(["Meetings", "chat"]);
    inLanguage("tr");
    expect([usageSourceLabel("meetings"), usageSourceLabel("chat")]).toEqual(["Toplantılar", "chat"]);
  });

  it("is named in the row of requests without a session, not in a chat of that name", () => {
    const name = (key: string, label: string) => usageSessionName({ key, label } as never);
    inLanguage("en");
    expect(name("usage:unattributed:meetings", "No session (meetings)")).toBe("No session (Meetings)");
    expect(name("agent:main:x", "No session (meetings)")).toBe("No session (meetings)");
    inLanguage("tr");
    expect(name("usage:unattributed:meetings", "Oturumsuz (meetings)")).toBe("Oturumsuz (Toplantılar)");
  });

  it("is named in the channel filter, which still sends the source itself", () => {
    inLanguage("tr");
    const options = usageQueryFieldOptions(["chat", "meetings"], { meetings: 2 }, [], usageQueryValueLabel("channel"));
    expect(options.map((o) => [o.value, o.label, o.count])).toEqual([["chat", "chat", undefined], ["meetings", "Toplantılar", 2]]);
    // a model that happens to have that name is not a source
    expect(usageQueryFieldOptions(["meetings"], undefined, [], usageQueryValueLabel("model"))[0]?.label).toBe("meetings");
  });
});
