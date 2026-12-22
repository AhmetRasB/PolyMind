// POLYMIND: unit tests of the Talk page helpers.
import { describe, expect, it } from "vitest";
import {
  autoUsesBrowserVoice,
  browserSpeechGuardMs,
  canInterrupt,
  effectiveLanguage,
  pickBrowserVoice,
  shortenedSpeech,
  turkishBadge,
  voiceQuality,
  wantsBetterVoice,
  cleanForSpeech,
  initialVad,
  messageText,
  phaseAfterTurn,
  pickRecorderMime,
  rmsOf,
  speechLang,
  splitForSpeech,
  stepVad,
  VAD_DEFAULTS,
} from "./logic.ts";

describe("cleanForSpeech", () => {
  it("drops code blocks and markdown marks", () => {
    const text = "# Title\nSome **bold** and `code` with a [link](http://x.y).\n```rust\nfn main() {}\n```\n- item\nDone.";
    expect(cleanForSpeech(text)).toBe("Title Some bold and code with a link. item Done.");
  });
  it("is empty for code only", () => {
    expect(cleanForSpeech("```\nonly code\n```")).toBe("");
  });
});

describe("splitForSpeech", () => {
  it("keeps short text in one piece", () => {
    expect(splitForSpeech("Hello there. How are you?")).toEqual(["Hello there. How are you?"]);
  });
  it("splits at sentence ends under the limit", () => {
    const pieces = splitForSpeech("One two three. Four five six. Seven eight nine.", 20);
    expect(pieces).toEqual(["One two three.", "Four five six.", "Seven eight nine."]);
  });
  it("cuts a sentence that is longer than the limit", () => {
    const pieces = splitForSpeech("a".repeat(25), 10);
    expect(pieces.map((p) => p.length)).toEqual([10, 10, 5]);
  });
  it("returns nothing for nothing", () => {
    expect(splitForSpeech("   ")).toEqual([]);
  });
});

describe("stepVad", () => {
  const cfg = { ...VAD_DEFAULTS, silenceMs: 500, idleTimeoutMs: 2000, maxMs: 10_000 };
  it("signals the first speech once and then the end of the turn after silence", () => {
    let s = initialVad();
    let r = stepVad(s, 0.1, 100, cfg);
    expect(r.event).toBe("speech");
    s = r.state;
    r = stepVad(s, 0.1, 100, cfg);
    expect(r.event).toBe("none");
    s = r.state;
    for (let i = 0; i < 4; i += 1) {
      r = stepVad(s, 0.001, 100, cfg);
      expect(r.event).toBe("none");
      s = r.state;
    }
    r = stepVad(s, 0.001, 100, cfg);
    expect(r.event).toBe("endOfTurn");
  });
  it("gives up when nobody speaks", () => {
    let s = initialVad();
    let last = "none";
    for (let i = 0; i < 25; i += 1) {
      const r = stepVad(s, 0, 100, cfg);
      s = r.state;
      last = r.event;
      if (last !== "none") {
        break;
      }
    }
    expect(last).toBe("noSpeech");
  });
  it("stops very long turns", () => {
    const r = stepVad({ heardSpeech: true, quietMs: 0, totalMs: 9950 }, 0, 100, cfg);
    expect(r.event).toBe("maxLength");
  });
});

describe("misc", () => {
  it("rms", () => {
    expect(rmsOf([])).toBe(0);
    expect(rmsOf([1, -1, 1, -1])).toBe(1);
  });
  it("picks the first supported recorder type", () => {
    expect(pickRecorderMime((m) => m === "audio/mp4")).toBe("audio/mp4");
    expect(pickRecorderMime(() => false)).toBeUndefined();
  });
  it("interrupt is possible while the assistant works", () => {
    expect(canInterrupt("speaking")).toBe(true);
    expect(canInterrupt("thinking")).toBe(true);
    expect(canInterrupt("listening")).toBe(false);
    expect(canInterrupt("idle")).toBe(false);
  });
  it("listens again only in continuous mode", () => {
    expect(phaseAfterTurn("continuous", false)).toBe("listening");
    expect(phaseAfterTurn("continuous", true)).toBe("idle");
    expect(phaseAfterTurn("push", false)).toBe("idle");
  });
  it("reads message text in its forms", () => {
    expect(messageText({ text: "a" })).toBe("a");
    expect(messageText({ content: "b" })).toBe("b");
    expect(messageText({ content: [{ type: "text", text: "c" }, { type: "tool" }, { text: "d" }] })).toBe("cd");
    expect(messageText(null)).toBe("");
  });
  it("maps language codes", () => {
    expect(speechLang("tr", "en-US")).toBe("tr-TR");
    expect(speechLang("auto", "tr")).toBe("tr-TR");
    expect(speechLang("xx", "en")).toBe("xx");
  });
});

describe("browser voices", () => {
  const voices = [
    { name: "Samantha", lang: "en-US" },
    { name: "Yelda", lang: "tr-TR", localService: true },
    { name: "Yelda (Enhanced)", lang: "tr-TR", localService: true },
    { name: "Yelda (Premium)", lang: "tr-TR", localService: true },
    { name: "Cem", lang: "tr_TR" },
  ];
  it("grades voices by their name", () => {
    expect(voiceQuality(voices[3]!)).toBe(3);
    expect(voiceQuality(voices[2]!)).toBe(2);
    expect(voiceQuality(voices[1]!)).toBe(0);
  });
  it("never picks a macOS novelty voice on its own", () => {
    const pool = [
      { name: "Bad News", lang: "en-US", localService: true },
      { name: "Whisper", lang: "en-US", localService: true },
      { name: "Samantha", lang: "en-US", localService: true },
    ];
    expect(voiceQuality(pool[0]!)).toBe(-1);
    expect(pickBrowserVoice(pool, "en")?.name).toBe("Samantha");
  });
  it("picks the premium Turkish voice, never another language", () => {
    expect(pickBrowserVoice(voices, "tr", "", "tr-TR")?.name).toBe("Yelda (Premium)");
    expect(pickBrowserVoice(voices.slice(0, 2), "tr")?.name).toBe("Yelda");
    expect(pickBrowserVoice(voices.slice(0, 1), "tr")).toBeUndefined();
  });
  it("keeps the voice the user chose", () => {
    expect(pickBrowserVoice(voices, "tr", "Cem")?.name).toBe("Cem");
    expect(pickBrowserVoice(voices, "tr", "Gone")?.name).toBe("Yelda (Premium)");
  });
  it("hints at a better voice only when the best is basic", () => {
    expect(wantsBetterVoice(pickBrowserVoice(voices.slice(0, 2), "tr"))).toBe(true);
    expect(wantsBetterVoice(pickBrowserVoice(voices, "tr"))).toBe(false);
    expect(wantsBetterVoice(undefined)).toBe(true);
  });
});

describe("language aware models", () => {
  it("resolves the working language", () => {
    expect(effectiveLanguage("auto", "tr")).toBe("tr");
    expect(effectiveLanguage("auto", "en-US")).toBe("en");
    expect(effectiveLanguage("de", "tr")).toBe("de");
  });
  it("shows the Turkish badge only for Turkish", () => {
    const m = { id: "gemini/x", turkish: true, turkishReason: "Free with a key" };
    expect(turkishBadge(m, "tr")?.reason).toBe("Free with a key");
    expect(turkishBadge(m, "en")).toBeNull();
    expect(turkishBadge({ id: "a" }, "tr")).toBeNull();
  });
  it("prefers the system Turkish voice over a server voice that is not Gemini", () => {
    const base = { modelCount: 2, auto: "edge/neural", autoTier: 6, lang: "tr", hasLanguageVoice: true };
    expect(autoUsesBrowserVoice(base)).toBe(true);
    expect(autoUsesBrowserVoice({ ...base, auto: "gemini/gemini-3.8-flash-tts", autoTier: 0 })).toBe(false);
    expect(autoUsesBrowserVoice({ ...base, hasLanguageVoice: false })).toBe(false);
    expect(autoUsesBrowserVoice({ ...base, auto: null })).toBe(true);
    expect(autoUsesBrowserVoice({ ...base, modelCount: 0 })).toBe(true);
    expect(autoUsesBrowserVoice({ ...base, lang: "en" })).toBe(false);
  });
});

describe("sweep fixes", () => {
  it("does not read rules, table separators, pipes or image marks aloud", () => {
    expect(cleanForSpeech("Intro\n---\n| a | b |\n|---|:-:|\n| 1 | 2 |\n![chart](x.png)")).toBe("Intro a b 1 2 chart");
  });
  it("falls back to English for an empty page language", () => {
    expect(effectiveLanguage("auto", "")).toBe("en");
    expect(effectiveLanguage("", "tr-TR")).toBe("tr");
  });
  it("drops a chosen voice of another language once the language changes", () => {
    const voices = [
      { name: "Samantha", lang: "en-US" },
      { name: "Yelda", lang: "tr-TR" },
    ];
    expect(pickBrowserVoice(voices, "tr", "Samantha")?.name).toBe("Yelda");
    expect(pickBrowserVoice(voices, "en", "Samantha")?.name).toBe("Samantha");
    // No voice of the language at all: the user's pick is better than nothing.
    expect(pickBrowserVoice(voices, "de", "Samantha")?.name).toBe("Samantha");
  });
  it("waits longer for slow browser speech", () => {
    expect(browserSpeechGuardMs(100, 0.5)).toBeGreaterThan(browserSpeechGuardMs(100, 1));
    expect(browserSpeechGuardMs(100, 2)).toBe(browserSpeechGuardMs(100, 1));
    expect(browserSpeechGuardMs(100, Number.NaN)).toBe(browserSpeechGuardMs(100, 1));
    // 360 characters at half speed take about 48 s: the guard must not cut in first.
    expect(browserSpeechGuardMs(360, 0.5)).toBeGreaterThan(60_000);
  });
});

describe("second pass: long and unicode speech", () => {
  it("cuts a long sentence at a space, not inside a word", () => {
    const pieces = splitForSpeech("alpha beta gamma delta epsilon zeta", 12);
    expect(pieces.every((p) => p.length <= 12)).toBe(true);
    expect(pieces.join(" ")).toBe("alpha beta gamma delta epsilon zeta");
  });
  it("never splits an emoji into half a surrogate pair", () => {
    // "a" then emoji: the limit of 10 falls right after a high surrogate.
    const pieces = [...splitForSpeech("a" + "😀".repeat(5) + "b" + "😀".repeat(4), 10), ...splitForSpeech("a😀".repeat(20), 10)];
    expect(splitForSpeech("a" + "😀".repeat(5) + "b" + "😀".repeat(4), 10)[0]).toBe("a" + "😀".repeat(4));
    for (const p of pieces) {
      expect(p.length).toBeLessThanOrEqual(10);
      expect(/[\ud800-\udbff](?![\udc00-\udfff])|(?<![\ud800-\udbff])[\udc00-\udfff]/.test(p)).toBe(false);
      // A lone surrogate would make JSON the server cannot read.
      expect(() => encodeURIComponent(p)).not.toThrow();
    }
    expect(splitForSpeech("a😀".repeat(20), 10).join("")).toBe("a😀".repeat(20));
  });
  it("keeps Turkish letters intact", () => {
    expect(splitForSpeech("Çok güzel. Şimdi ığdır öğün!", 12)).toEqual(["Çok güzel.", "Şimdi ığdır", "öğün!"]);
  });
  it("drops pieces with nothing to say", () => {
    expect(splitForSpeech("…")).toEqual([]);
    expect(splitForSpeech("Done.\n\n---\n\n?!")).toEqual(["Done."]);
  });
});

describe("shortened speech (S2-66)", () => {
  it("reports the counts when the server read only the start", () => {
    expect(shortenedSpeech({ truncated: true, spokenChars: 4000, totalChars: 5200 })).toEqual({ spoken: 4000, total: 5200 });
    expect(shortenedSpeech({ truncated: false, spokenChars: 10, totalChars: 10 })).toBeNull();
    expect(shortenedSpeech({})).toBeNull();
    expect(shortenedSpeech(null)).toBeNull();
    expect(shortenedSpeech({ truncated: true })).toEqual({ spoken: 0, total: 0 });
  });
});
