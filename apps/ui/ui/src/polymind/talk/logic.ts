// POLYMIND: pure helpers of the Talk page (no DOM, no network), unit tested in logic.test.ts.

export type TalkPhase = "idle" | "listening" | "transcribing" | "thinking" | "speaking" | "error";

export type TalkMode = "continuous" | "push";

export const LANGUAGES: readonly { code: string; en: string; tr: string }[] = [
  { code: "auto", en: "Detect automatically", tr: "Otomatik algıla" },
  { code: "en", en: "English", tr: "İngilizce" },
  { code: "tr", en: "Turkish", tr: "Türkçe" },
  { code: "de", en: "German", tr: "Almanca" },
  { code: "fr", en: "French", tr: "Fransızca" },
  { code: "es", en: "Spanish", tr: "İspanyolca" },
  { code: "it", en: "Italian", tr: "İtalyanca" },
  { code: "pt", en: "Portuguese", tr: "Portekizce" },
  { code: "nl", en: "Dutch", tr: "Felemenkçe" },
  { code: "pl", en: "Polish", tr: "Lehçe" },
  { code: "ru", en: "Russian", tr: "Rusça" },
  { code: "uk", en: "Ukrainian", tr: "Ukraynaca" },
  { code: "ar", en: "Arabic", tr: "Arapça" },
  { code: "hi", en: "Hindi", tr: "Hintçe" },
  { code: "ja", en: "Japanese", tr: "Japonca" },
  { code: "ko", en: "Korean", tr: "Korece" },
  { code: "zh", en: "Chinese", tr: "Çince" },
];

/** BCP 47 tag for the browser's speech synthesis from a two letter code (auto = the page language). */
export function speechLang(code: string, pageLocale: string): string {
  const base = code === "auto" ? pageLocale.split("-")[0] || "en" : code;
  const full: Record<string, string> = { en: "en-US", tr: "tr-TR", de: "de-DE", fr: "fr-FR", es: "es-ES", it: "it-IT", pt: "pt-BR", nl: "nl-NL", pl: "pl-PL", ru: "ru-RU", uk: "uk-UA", ar: "ar-SA", hi: "hi-IN", ja: "ja-JP", ko: "ko-KR", zh: "zh-CN" };
  return full[base] ?? base;
}

/** What is said out loud: no code blocks, no markdown marks, no link targets. Mirrors the server's cleaning. */
export function cleanForSpeech(text: string): string {
  const out: string[] = [];
  let fenced = false;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trimStart();
    if (line.startsWith("```") || line.startsWith("~~~")) {
      fenced = !fenced;
      continue;
    }
    if (fenced) {
      continue;
    }
    // Horizontal rules (---, ***, ___) and table separator rows say nothing.
    if (/^([-*_]\s*){3,}$/.test(line.trim()) || /^\|?[\s:|-]+\|[\s:|-]*$/.test(line.trim())) {
      continue;
    }
    const cleaned = line
      .replace(/^[#>]+\s*/, "")
      .replace(/^[-*+]\s+/, "")
      .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
      .replace(/\s*\|\s*/g, " ")
      .replace(/[*`_~]/g, "")
      .trim();
    if (cleaned) {
      out.push(cleaned);
    }
  }
  return out.join(" ");
}

/** Cuts a sentence longer than `max` at the last space before the limit (else exactly at the limit), never inside a
 *  UTF-16 surrogate pair: half an emoji is not valid JSON for the server and garbles the browser voice. */
function hardSplit(sentence: string, max: number): string[] {
  const out: string[] = [];
  let rest = sentence.trim();
  while (rest.length > max) {
    let cut = rest.lastIndexOf(" ", max);
    if (cut < max / 2) {
      cut = max;
      const code = rest.charCodeAt(cut - 1);
      if (code >= 0xd800 && code <= 0xdbff) {
        cut -= 1; // keep the pair together
      }
    }
    out.push(rest.slice(0, cut).trim());
    rest = rest.slice(cut).trim();
  }
  if (rest) {
    out.push(rest);
  }
  return out.filter(Boolean);
}

/** A piece made only of punctuation or symbols has nothing to say (the server refuses it as empty). */
const speakable = (piece: string) => /[\p{L}\p{N}]/u.test(piece);

/** Sentence-aligned pieces of at most `max` characters, so the first words are heard quickly. */
export function splitForSpeech(text: string, max = 360): string[] {
  const clean = cleanForSpeech(text);
  if (!clean) {
    return [];
  }
  const sentences = clean.match(/[^.!?…。！？]+[.!?…。！？]*\s*/g) ?? [clean];
  const pieces: string[] = [];
  let cur = "";
  const push = () => {
    if (cur.trim()) {
      pieces.push(cur.trim());
    }
    cur = "";
  };
  for (const sentence of sentences) {
    if (sentence.length > max) {
      push();
      pieces.push(...hardSplit(sentence, max));
      continue;
    }
    if ((cur + sentence).length > max) {
      push();
    }
    cur += sentence;
  }
  push();
  return pieces.filter((p) => p && speakable(p));
}

export type VadState = { heardSpeech: boolean; quietMs: number; totalMs: number };
export type VadConfig = { threshold: number; silenceMs: number; maxMs: number; idleTimeoutMs: number };
export type VadEvent = "none" | "speech" | "endOfTurn" | "maxLength" | "noSpeech";

export const VAD_DEFAULTS: VadConfig = { threshold: 0.02, silenceMs: 1000, maxMs: 90_000, idleTimeoutMs: 45_000 };

export function initialVad(): VadState {
  return { heardSpeech: false, quietMs: 0, totalMs: 0 };
}

/** One step of the end-of-turn detector: feed the loudness (rms, 0..1) of the last `dtMs` milliseconds. */
export function stepVad(state: VadState, rms: number, dtMs: number, cfg: VadConfig): { state: VadState; event: VadEvent } {
  const totalMs = state.totalMs + dtMs;
  if (rms >= cfg.threshold) {
    const first = !state.heardSpeech;
    return { state: { heardSpeech: true, quietMs: 0, totalMs }, event: first ? "speech" : "none" };
  }
  const quietMs = state.quietMs + dtMs;
  const next = { heardSpeech: state.heardSpeech, quietMs, totalMs };
  if (totalMs >= cfg.maxMs) {
    return { state: next, event: "maxLength" };
  }
  if (state.heardSpeech && quietMs >= cfg.silenceMs) {
    return { state: next, event: "endOfTurn" };
  }
  if (!state.heardSpeech && totalMs >= cfg.idleTimeoutMs) {
    return { state: next, event: "noSpeech" };
  }
  return { state: next, event: "none" };
}

export function rmsOf(samples: ArrayLike<number>): number {
  if (samples.length === 0) {
    return 0;
  }
  let sum = 0;
  for (let i = 0; i < samples.length; i += 1) {
    sum += samples[i]! * samples[i]!;
  }
  return Math.sqrt(sum / samples.length);
}

/** The first recording format the browser can produce (Chrome and Firefox: webm/ogg, Safari: mp4). */
export function pickRecorderMime(isSupported: (mime: string) => boolean): string | undefined {
  return ["audio/webm;codecs=opus", "audio/webm", "audio/ogg;codecs=opus", "audio/mp4"].find((m) => isSupported(m));
}

/** Can the user interrupt in this phase? */
export function canInterrupt(phase: TalkPhase): boolean {
  return phase === "transcribing" || phase === "thinking" || phase === "speaking";
}

export function isBusy(phase: TalkPhase): boolean {
  return phase !== "idle" && phase !== "error";
}

/** After an answer: listen again (continuous mode) or go back to idle (push to talk). */
export function phaseAfterTurn(mode: TalkMode, stopped: boolean): TalkPhase {
  return !stopped && mode === "continuous" ? "listening" : "idle";
}

export type Turn = { id: string; role: "user" | "assistant"; text: string; pending?: boolean };

/** Text of a gateway chat message (string content, content parts or a `text` field). */
export function messageText(message: unknown): string {
  if (!message || typeof message !== "object") {
    return "";
  }
  const m = message as { text?: unknown; content?: unknown };
  if (typeof m.text === "string") {
    return m.text;
  }
  if (typeof m.content === "string") {
    return m.content;
  }
  if (Array.isArray(m.content)) {
    return m.content
      .map((part) => (part && typeof part === "object" && typeof (part as { text?: unknown }).text === "string" ? (part as { text: string }).text : ""))
      .join("");
  }
  return "";
}

/** base64 of a Blob without the data: prefix. */
export async function blobToBase64(blob: Blob): Promise<string> {
  const bytes = new Uint8Array(await blob.arrayBuffer());
  let binary = "";
  const step = 0x8000;
  for (let i = 0; i < bytes.length; i += step) {
    binary += String.fromCharCode(...bytes.subarray(i, i + step));
  }
  return btoa(binary);
}

export function base64ToBlob(b64: string, mime: string): Blob {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return new Blob([bytes], { type: mime });
}

// ------------------------------------------------------------------ language aware voices

export type BrowserVoice = { name: string; lang: string; localService?: boolean; default?: boolean };

/** Two letter language the page works in: the chosen one, else the page language. */
export function effectiveLanguage(chosen: string, pageLocale: string): string {
  const code = chosen === "auto" || !chosen ? pageLocale : chosen;
  return (code.split(/[-_]/)[0] || "en").toLowerCase();
}

/** 0 = basic, 1 = on this device, 2 = natural / neural / enhanced, 3 = premium. From the name the system gives the voice. */
/** macOS joke voices ("Bad News", "Bubbles", "Whisper"...): never picked on their own. */
const NOVELTY_VOICE = /^(albert|bad news|bahh|bells|boing|bubbles|cellos|good news|jester|organ|superstar|trinoids|whisper|wobble|zarvox|fred|junior|kathy|ralph)\b/i;

export function voiceQuality(v: BrowserVoice): number {
  const n = v.name.toLowerCase();
  if (NOVELTY_VOICE.test(n)) {
    return -1;
  }
  if (/premium|siri|studio/.test(n)) {
    return 3;
  }
  if (/enhanced|improved|natural|neural|online|yüksek/.test(n)) {
    return 2;
  }
  return v.localService === false ? 1 : 0;
}

function sameLanguage(v: BrowserVoice, lang: string): boolean {
  return v.lang.split(/[-_]/)[0]?.toLowerCase() === lang.toLowerCase();
}

/** The voice to speak with: the one the user chose if it still exists and speaks the language (or the system has no
 *  voice of the language at all), else the best voice of the language (premium / enhanced / natural first, the exact
 *  region such as tr-TR before others), else none. A voice picked for another language is not used after the
 *  language changes: Turkish text read by an English voice is unintelligible. */
export function pickBrowserVoice(voices: readonly BrowserVoice[], lang: string, preferredName = "", region = ""): BrowserVoice | undefined {
  const pool = voices.filter((v) => sameLanguage(v, lang));
  if (preferredName) {
    const chosen = voices.find((v) => v.name === preferredName);
    if (chosen && (pool.length === 0 || sameLanguage(chosen, lang))) {
      return chosen;
    }
  }
  const exact = (v: BrowserVoice) => (region && v.lang.replace("_", "-").toLowerCase() === region.toLowerCase() ? 1 : 0);
  return [...pool].sort((a, b) => voiceQuality(b) - voiceQuality(a) || exact(b) - exact(a) || Number(b.default ?? false) - Number(a.default ?? false) || a.name.localeCompare(b.name))[0];
}

/** How long the browser may take to say `piece` at `rate` before the page stops waiting for its `end` event (some
 *  browsers never fire it). Generous: about 8 characters a second at normal speed, slower speech waits longer. */
export function browserSpeechGuardMs(pieceLength: number, rate: number): number {
  const r = Number.isFinite(rate) && rate > 0 ? rate : 1;
  return Math.round(5000 + (pieceLength * 125) / Math.min(1, r));
}

/** Should the page offer the "download an enhanced voice" hint? */
export function wantsBetterVoice(v: BrowserVoice | undefined): boolean {
  return !v || voiceQuality(v) < 2;
}

export type ModelLang = { id: string; turkish?: boolean; turkishReason?: string | null; unfitForLanguage?: boolean };

/** The "Recommended for Turkish" badge text and the one-line reason; only when the working language is Turkish. */
export function turkishBadge(m: ModelLang, lang: string): { reason: string } | null {
  if (lang !== "tr" || !m.turkishReason) {
    return null;
  }
  return { reason: m.turkishReason };
}

/**
 * Does automatic speech use the browser's own voice? True when no server voice exists or none fits the language, and
 * for Turkish also when the best server voice is not Gemini (tier 0) but the system has a Turkish voice.
 */
export function autoUsesBrowserVoice(o: { modelCount: number; auto: string | null; autoTier: number | null | undefined; lang: string; hasLanguageVoice: boolean }): boolean {
  if (o.modelCount === 0 || !o.auto) {
    return true;
  }
  return o.lang === "tr" && (o.autoTier ?? 9) > 0 && o.hasLanguageVoice;
}

/**
 * The server read only the start of a long text (talk.speak `truncated`, feat_talk.rs MAX_SPEECH_CHARS): the counts to
 * tell the user, else null.
 */
export function shortenedSpeech(reply: { truncated?: unknown; spokenChars?: unknown; totalChars?: unknown } | null | undefined): { spoken: number; total: number } | null {
  if (reply?.truncated !== true) {
    return null;
  }
  const spoken = typeof reply.spokenChars === "number" && Number.isFinite(reply.spokenChars) ? reply.spokenChars : 0;
  const total = typeof reply.totalChars === "number" && Number.isFinite(reply.totalChars) ? reply.totalChars : 0;
  return { spoken, total };
}
