import { describe, expect, it } from "vitest";
import { CALENDAR_EN_KEYS, CALENDAR_TR_KEYS } from "./calendar-i18n.ts";
import {
  agoParts,
  connectorSteps,
  failedCount,
  groupEvents,
  icsFileProblem,
  isAdvertised,
  linkProblem,
  minutesUntil,
  peopleCount,
  startingSoon,
  type CalEvent,
} from "./calendar-logic.ts";

const MIN = 60_000;
const HOUR = 3_600_000;
const NOW = new Date(2026, 0, 14, 10, 0, 0).getTime(); // a Wednesday, 10:00 local

function ev(id: string, startMs: number, lenMin = 30, extra: Partial<CalEvent> = {}): CalEvent {
  return { id, uid: id, title: id, startMs, endMs: startMs + lenMin * MIN, allDay: false, attendees: [], recurring: false, sourceId: "s", sourceName: "S", ...extra };
}

describe("groupEvents", () => {
  it("buckets by day, puts running meetings first and drops finished ones", () => {
    const list = [
      ev("done", NOW - 2 * HOUR),
      ev("running", NOW - 10 * MIN),
      ev("soon", NOW + HOUR),
      ev("tomorrow", new Date(2026, 0, 15, 9).getTime()),
      ev("friday", new Date(2026, 0, 16, 9).getTime()),
      ev("nextmonth", new Date(2026, 1, 20, 9).getTime()),
    ];
    const g = groupEvents(list, NOW);
    expect(g.map((x) => x.key)).toEqual(["now", "today", "tomorrow", "week", "later"]);
    expect(g[0]!.events.map((e) => e.id)).toEqual(["running"]);
    expect(g.flatMap((x) => x.events).some((e) => e.id === "done")).toBe(false);
  });

  it("keeps an all-day event on its day and never calls it running", () => {
    const start = new Date(2026, 0, 14).getTime();
    const g = groupEvents([ev("holiday", start, 24 * 60, { allDay: true, startDate: "2026-01-14", endDate: "2026-01-14" })], NOW);
    expect(g).toHaveLength(1);
    expect(g[0]!.key).toBe("today");
  });
});

describe("startingSoon", () => {
  it("returns events inside the lead time, not dismissed, not all-day, not long started", () => {
    const list = [ev("a", NOW + 4 * MIN), ev("b", NOW + 20 * MIN), ev("c", NOW - 6 * MIN), ev("d", NOW + 2 * MIN, 30, { allDay: true }), ev("e", NOW + MIN)];
    expect(startingSoon(list, NOW, 5, new Set(["e"])).map((x) => x.id)).toEqual(["a"]);
    expect(startingSoon(list, NOW, 30, new Set()).map((x) => x.id)).toEqual(["e", "a", "b"]);
    expect(minutesUntil(list[0]!, NOW)).toBe(4);
  });
});

describe("helpers", () => {
  it("counts people without duplicates", () => {
    const e = ev("x", NOW, 30, { organizer: { email: "A@x.com" }, attendees: [{ email: "a@x.com" }, { email: "b@x.com" }, { name: "Can" }, {}] });
    expect(peopleCount(e)).toBe(3);
  });

  it("validates links and files", () => {
    expect(linkProblem("  ")).toBe("empty");
    expect(linkProblem("ftp://x")).toBe("scheme");
    expect(linkProblem("webcal://calendar.example.com/a.ics")).toBeNull();
    expect(linkProblem("https://calendar.google.com/x.ics")).toBeNull();
    expect(icsFileProblem({ name: "a.txt", size: 1 })).toBe("notIcs");
    expect(icsFileProblem({ name: "a.ICS", size: 6 * 1024 * 1024 })).toBe("tooBig");
    expect(icsFileProblem({ name: "a.ics", size: 100 })).toBeNull();
  });

  it("says how old a sync is", () => {
    expect(agoParts(NOW - 20_000, NOW)?.key).toBe("time.justNow");
    expect(agoParts(NOW - 5 * MIN, NOW)).toEqual({ key: "time.minAgo", n: 5 });
    expect(agoParts(NOW - 3 * HOUR, NOW)).toEqual({ key: "time.hourAgo", n: 3 });
    expect(agoParts(null, NOW)).toBeNull();
  });

  it("lists the missing connector steps and advertised methods honestly", () => {
    expect(connectorSteps({ key: "google", state: "notInstalled" })).toHaveLength(3);
    expect(connectorSteps({ key: "microsoft", state: "notInstalled" })[0]).toBe("conn.step.ms.azure");
    expect(connectorSteps({ key: "google", state: "ready" })).toEqual([]);
    expect(isAdvertised(["a", "polymind.meetings.record.start"], "polymind.meetings.record.start")).toBe(true);
    expect(isAdvertised(undefined, "x")).toBe(false);
  });

  it("counts failed sources", () => {
    expect(
      failedCount(
        [{ id: "1", kind: "ics-url", name: "a", enabled: true, eventCount: 0, lastOk: false }],
        [{ id: "m", key: "google", catalogId: "g", installed: true, state: "ready", enabled: false, eventCount: 0, lastOk: false }],
      ),
    ).toBe(1);
  });

  it("has Turkish text for every English key", () => {
    expect(CALENDAR_TR_KEYS.sort()).toEqual(CALENDAR_EN_KEYS.sort());
  });
});
