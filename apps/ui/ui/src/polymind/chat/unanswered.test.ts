import { describe, expect, it } from "vitest";
import { chatStringTables } from "./i18n.ts";
import { groupUnanswered } from "./unanswered.ts";

describe("a question stopped before any answer (S1-33)", () => {
  it("reads the server's polymindUnanswered note on the last user message", () => {
    expect(groupUnanswered([{ message: { role: "user", content: "hi", polymindUnanswered: "stopped" } }])).toBe("stopped");
    // an earlier message of the group does not count, only the one the footer belongs to
    expect(
      groupUnanswered([
        { message: { role: "user", polymindUnanswered: "stopped" } },
        { message: { role: "user", content: "again" } },
      ]),
    ).toBeNull();
  });
  it("ignores answers, unknown reasons and messages without the note", () => {
    expect(groupUnanswered([{ message: { role: "assistant", polymindUnanswered: "stopped" } }])).toBeNull();
    expect(groupUnanswered([{ message: { role: "user", polymindUnanswered: "lost" } }])).toBeNull();
    expect(groupUnanswered([{ message: { role: "user" } }])).toBeNull();
    expect(groupUnanswered([])).toBeNull();
    expect(groupUnanswered([{ message: null }])).toBeNull();
  });
});

describe("the stopped-question texts", () => {
  it("exist in English and Turkish", () => {
    for (const key of ["unanswered.stopped", "unanswered.retry", "stop.done"] as const) {
      expect(chatStringTables.en[key].length).toBeGreaterThan(0);
      expect(chatStringTables.tr[key]).not.toBe(chatStringTables.en[key]);
    }
  });
});
