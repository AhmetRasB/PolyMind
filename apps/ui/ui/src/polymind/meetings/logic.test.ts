import { describe, expect, it } from "vitest";
import {
  clock,
  extensionForMime,
  fromLocalInput,
  linesOf,
  modelOptions,
  parseParticipants,
  segmentsToText,
  statusKey,
  toLocalInput,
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
