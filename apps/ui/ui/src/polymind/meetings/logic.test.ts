import { describe, expect, it } from "vitest";
import { MEETINGS_STRING_KEYS, MEETINGS_TR_KEYS, pm } from "./i18n.ts";
import { pmr, RECORD_STRING_KEYS } from "./record-i18n.ts";
import { cal, CALENDAR_EN_KEYS } from "./calendar-i18n.ts";
import {
  audioUploadLimit,
  clock,
  extensionForMime,
  foldText,
  fromLocalInput,
  summaryPartShown,
  summaryProgressOf,
  isDuplicateItem,
  summaryIsStale,
  linesOf,
  meetingDateText,
  modelOptions,
  parseParticipants,
  segmentsToText,
  savedAudioChoices,
  speakerKey,
  statusKey,
  toLocalInput, changedMeetingOf,
} from "./logic.ts";

describe("meetings logic", () => {
  it("parses participants without blanks or duplicates", () => {
    expect(parseParticipants("Ayse, Can ; ayse\n Deniz ,, ")).toEqual(["Ayse", "Can", "Deniz"]);
    expect(parseParticipants("   ")).toEqual([]);
  });

  it("formats clocks", () => {
    expect(clock(5_000)).toBe("00:05");
    expect(clock(3_903_000)).toBe("1:05:03");
    expect(clock(-5)).toBe("00:00");
    expect(clock(Number.NaN)).toBe("00:00");
    expect(clock(Number.POSITIVE_INFINITY)).toBe("00:00");
  });

  it("writes the timeline text format the server parses back", () => {
    const text = segmentsToText([
      { seq: 0, startMs: 12_000, speaker: "Ayse", text: "Merhaba." },
      { seq: 1, text: "No speaker, no time." },
    ]);
    expect(text).toBe("[00:12] Ayse: Merhaba.\n\nNo speaker, no time.");
  });

  it("converts local datetime values", () => {
    const ms = new Date(2026, 11, 21, 9, 30).getTime();
    expect(toLocalInput(ms)).toBe("2026-12-21T09:30");
    expect(fromLocalInput("2026-12-21T09:30")).toBe(ms);
    expect(fromLocalInput("")).toBeNull();
    expect(fromLocalInput("nonsense")).toBeNull();
    // a damaged date falls back to a valid input value instead of "NaN-NaN-..."
    expect(toLocalInput(Number.NaN)).toMatch(/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}$/u);
  });

  it("formats meeting dates without throwing on damaged values", () => {
    const ms = new Date(2026, 11, 21, 9, 30).getTime();
    expect(meetingDateText(ms, "tr")).toContain("2026");
    expect(meetingDateText(ms, "en")).toContain("2026");
    expect(meetingDateText(Number.NaN, "tr")).toBe("");
    expect(meetingDateText(9e15, "en")).toBe("");
    expect(meetingDateText(undefined, "en")).toBe("");
  });

  it("folds text for transcript search", () => {
    expect(foldText("İSTANBUL")).toBe("istanbul");
    expect(foldText("Ayşe Işık")).toBe("ayse isik");
    expect(foldText("ÇĞÖÜ")).toBe("cgou");
    expect(foldText("Crème Brûlée")).toBe("creme brulee");
    expect(foldText("İstanbul").includes(foldText("istan"))).toBe(true);
  });

  it("knows the live recording speakers", () => {
    expect(speakerKey("You")).toBe("you");
    expect(speakerKey("Others")).toBe("others");
    expect(speakerKey("Ayşe")).toBeNull();
    expect(speakerKey(null)).toBeNull();
  });

  it("reads one entry per line, dropping bullets", () => {
    expect(linesOf("- Ship Friday\n\n* Book room \n\u2022 Call vendor")).toEqual([
      "Ship Friday",
      "Book room",
      "Call vendor",
    ]);
  });

  it("keeps only concrete, available models", () => {
    const list = modelOptions({
      models: [
        { id: "auto", provider: "polymind" },
        { id: "p1", provider: "preset" },
        { id: "llama", name: "Llama", provider: "groq", providerName: "Groq", tags: ["free"] },
        { id: "gone", provider: "groq", available: false },
      ],
    });
    expect(list).toEqual([{ ref: "groq/llama", name: "Llama", providerName: "Groq", free: true }]);
  });

  it("picks the list status", () => {
    expect(statusKey({ status: "transcribing", segmentCount: 0, hasSummary: false })).toBe("transcribing");
    expect(statusKey({ status: "recording", segmentCount: 2, hasSummary: false })).toBe("recording");
    expect(statusKey({ status: "failed", segmentCount: 0, hasSummary: false })).toBe("failed");
    expect(statusKey({ status: "ready", segmentCount: 3, hasSummary: true })).toBe("summarized");
    expect(statusKey({ status: "ready", segmentCount: 3, hasSummary: false })).toBe("transcript");
    expect(statusKey({ status: "empty", segmentCount: 0, hasSummary: false })).toBe("empty");
  });

  it("maps recorder mime types to file extensions", () => {
    expect(extensionForMime("audio/webm;codecs=opus")).toBe("webm");
    expect(extensionForMime("audio/mp4")).toBe("m4a");
    expect(extensionForMime("audio/ogg")).toBe("ogg");
  });
});

describe("meetings strings", () => {
  it("has a Turkish string for every English key", () => {
    expect([...MEETINGS_TR_KEYS].sort()).toEqual([...MEETINGS_STRING_KEYS].sort());
  });

  it("has no pricing words and every placeholder survives translation", () => {
    const g = globalThis as { __locale?: string };
    const words = /\b(free|price|pricing|paid|billing|credit|plan)\b|ücretsiz|fiyat|ödeme|kredi/iu;
    const before = g.__locale;
    try {
      for (const locale of ["en", "tr"]) {
        g.__locale = locale;
        for (const k of MEETINGS_STRING_KEYS) {
          expect(pm(k), k).not.toMatch(words);
        }
        for (const k of RECORD_STRING_KEYS) {
          expect(pmr(k), k).not.toMatch(words);
        }
        for (const k of CALENDAR_EN_KEYS) {
          expect(cal(k), k).not.toMatch(words);
        }
      }
      const holes = (t: string) => [...t.matchAll(/\{(\w+)\}/gu)].map((m) => m[1]).sort();
      for (const k of MEETINGS_STRING_KEYS) {
        g.__locale = "en";
        const en = holes(pm(k));
        g.__locale = "tr";
        expect(holes(pm(k)), k).toEqual(en);
      }
      for (const k of RECORD_STRING_KEYS) {
        g.__locale = "en";
        const en = holes(pmr(k));
        g.__locale = "tr";
        expect(holes(pmr(k)), k).toEqual(en);
      }
    } finally {
      g.__locale = before;
    }
  });
});

describe("meeting summary state", () => {
  it("a transcript changed after the summary marks it stale; a hand-written one never is", () => {
    const summary = { overview: "o", decisions: [], actionItems: [], risks: [], generatedAt: 100, source: "model" as const };
    expect(summaryIsStale({ summary, transcriptUpdatedAt: 200 })).toBe(true);
    expect(summaryIsStale({ summary, transcriptUpdatedAt: 50 })).toBe(false);
    expect(summaryIsStale({ summary, transcriptUpdatedAt: undefined })).toBe(false);
    expect(summaryIsStale({ summary: { ...summary, source: "manual" as const }, transcriptUpdatedAt: 200 })).toBe(false);
  });
  it("the same action item typed again is found, whatever its case, punctuation or owner prefix", () => {
    const items = [{ text: "Book the venue" }, { text: "Deniz: Send the deck." }];
    expect(isDuplicateItem(items, "book the venue!")).toBe(true);
    expect(isDuplicateItem(items, "send the deck")).toBe(true);
    expect(isDuplicateItem(items, "Ali: Book the venue")).toBe(true);
    expect(isDuplicateItem(items, "Book the room")).toBe(false);
    expect(isDuplicateItem(items, "   ")).toBe(false);
  });
  it("only free API models are marked free; a signed-in subscription never is", () => {
    const opts = modelOptions({
      models: [
        { id: "llama", name: "Llama", provider: "groq", available: true, tags: ["free"] },
        { id: "opus", name: "Opus", provider: "claude-cli", available: true, tags: ["free"] },
        { id: "gpt", name: "GPT", provider: "openai", available: true, tags: ["subscription", "free"] },
      ],
    });
    const free = Object.fromEntries(opts.map((o) => [o.name, o.free]));
    expect(free).toEqual({ Llama: true, Opus: false, GPT: false });
  });
});

describe("audio upload size and the frame limit (S2-80)", () => {
  it("a 30 MB file is over the limit of a 25 MiB frame, before anything is read or sent", () => {
    const limit = audioUploadLimit(26_214_400);
    expect(limit).toBeLessThan(30 * 1000 * 1000);
    // the base64 of a file at the limit, plus the JSON around it, still fits in one frame
    expect(Math.ceil(limit / 3) * 4 + 64 * 1024).toBeLessThanOrEqual(26_214_400);
    expect(limit).toBeGreaterThan(18 * 1024 * 1024);
  });
  it("never goes above the server's own 64 MB, and falls back to it when the gateway names no frame limit", () => {
    expect(audioUploadLimit(500 * 1024 * 1024)).toBe(64 * 1024 * 1024);
    expect(audioUploadLimit(undefined)).toBe(64 * 1024 * 1024);
    expect(audioUploadLimit("big")).toBe(64 * 1024 * 1024);
  });
  it("says the limit in the message, in both languages", () => {
    expect(pm("audio.tooBig", { max: "19.9 MB" })).toContain("19.9 MB");
  });
});

describe("summary progress and Cancel (S2-112)", () => {
  const ev = (o: Record<string, unknown>) => ({ kind: "summary", meetingId: "m1", ...o });
  it("reads the server's progress event of this meeting only", () => {
    expect(summaryProgressOf(ev({ state: "running", part: 3, parts: 9 }), "m1")).toEqual({ state: "running", part: 3, parts: 9 });
    expect(summaryProgressOf(ev({ state: "running", part: 3, parts: 9 }), "m2")).toBeNull();
    expect(summaryProgressOf({ kind: "state", meetingId: "m1", state: "running" }, "m1")).toBeNull();
    expect(summaryProgressOf(ev({ state: "weird" }), "m1")).toBeNull();
    expect(summaryProgressOf(ev({ state: "cancelled", part: 0, parts: 0 }), "m1")).toEqual({ state: "cancelled", part: 0, parts: 0 });
    // bad numbers never show a part beyond the total
    expect(summaryProgressOf(ev({ state: "running", part: 12, parts: 9 }), "m1")).toEqual({ state: "running", part: 9, parts: 9 });
    expect(summaryProgressOf(ev({ state: "running", part: "3", parts: -1 }), "m1")).toEqual({ state: "running", part: 0, parts: 0 });
  });
  it("shows \"part 3/9\" only for a summary made of several model calls", () => {
    expect(summaryPartShown({ state: "running", part: 3, parts: 9 })).toBe(true);
    expect(summaryPartShown({ state: "running", part: 1, parts: 1 })).toBe(false);
    expect(summaryPartShown({ state: "done", part: 0, parts: 0 })).toBe(false);
    expect(summaryPartShown(null)).toBe(false);
    expect(pm("summary.part", { part: 3, parts: 9 })).toContain("3/9");
  });
});

describe("Turkish letters and other windows", () => {
  it("sees one person and one action item behind Turkish capitals", () => {
    expect(parseParticipants("İpek, ipek, IŞIK, ışık")).toEqual(["İpek", "IŞIK"]);
    expect(isDuplicateItem([{ text: "İncele" }], "incele")).toBe(true);
  });
  it("offers the saved recordings when there are several, newest first", () => {
    const a = { id: "rec-1", name: "recording.wav", size: 3 };
    const b = { id: "rec-2", name: "recording.wav", size: 4, offsetMs: 60_000 };
    expect(savedAudioChoices({})).toEqual([]);
    expect(savedAudioChoices({ recordings: [a] })).toEqual([]);
    expect(savedAudioChoices({ recordings: [a, b] }).map((x) => [x.id, x.n])).toEqual([["rec-2", 2], ["rec-1", 1]]);
    // an older one saved before audio had ids cannot be asked for by name
    const old = { name: "old.wav", size: 1 };
    expect(savedAudioChoices({ recordings: [old, b] })).toEqual([]);
    expect(savedAudioChoices({ recordings: [old, a, b] }).map((x) => x.id)).toEqual(["rec-2", "rec-1"]);
  });
  it("reads a change event and nothing else", () => {
    expect(changedMeetingOf({ kind: "changed", meetingId: "m1", reason: "deleted" })).toEqual({ id: "m1", deleted: true });
    expect(changedMeetingOf({ kind: "changed", meetingId: "m1", reason: "updated" })).toEqual({ id: "m1", deleted: false });
    expect(changedMeetingOf({ kind: "summary", meetingId: "m1" })).toBeNull();
    expect(changedMeetingOf(undefined)).toBeNull();
  });
});
