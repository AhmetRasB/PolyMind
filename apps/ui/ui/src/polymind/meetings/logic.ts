// POLYMIND: pure helpers of the Meetings page (no gateway) so they can be unit tested.

export type Segment = { seq: number; startMs?: number | null; speaker?: string | null; text: string };
export type ActionItem = { id: string; text: string; owner?: string | null; due?: string | null; done: boolean; source?: "ai" | "user" | null };
export type Summary = {
  overview: string;
  decisions: string[];
  actionItems: ActionItem[];
  risks: string[];
  model?: string | null;
  source: string;
  generatedAt: number;
  language?: string | null;
  /** The overview, decisions or risks were changed by hand after the model wrote them. */
  edited?: boolean;
};
export type SavedAudio = { id?: string; name: string; size: number; offsetMs?: number | null };
export type Meeting = {
  id: string;
  title: string;
  date: number;
  participants: string[];
  projectId?: string | null;
  projectName?: string | null;
  notes: string;
  source: string;
  status: "empty" | "transcribing" | "recording" | "ready" | "failed";
  error?: string | null;
  errorCode?: string | null;
  segments: Segment[];
  /** The newest audio. */
  audio?: { name: string; size: number } | null;
  /** Every audio file kept, oldest first (`audio` included). `id` is missing for one saved by an older version. */
  recordings?: SavedAudio[];
  job?: { jobIds: string[]; models: string[]; startedAt: number } | null;
  summary?: Summary | null;
  /** When the transcript last changed (a summary written before it is stale). */
  transcriptUpdatedAt?: number | null;
  createdAt: number;
  updatedAt: number;
};
export type MeetingRow = {
  id: string;
  title: string;
  date: number;
  participants: string[];
  projectId?: string | null;
  projectName?: string | null;
  status: Meeting["status"];
  segmentCount: number;
  hasSummary: boolean;
  actionOpen: number;
  overview?: string | null;
  hasAudio: boolean;
};

/** "Ayse, Can ; Deniz" -> ["Ayse", "Can", "Deniz"] (no blanks, no duplicates). */
export function parseParticipants(text: string): string[] {
  const out: string[] = [];
  for (const part of text.split(/[,;\n]/u)) {
    const name = part.trim();
    if (name && !out.some((o) => foldText(o) === foldText(name))) {
      out.push(name);
    }
  }
  return out;
}

/** ms -> `mm:ss` or `h:mm:ss`. */
export function clock(ms: number): string {
  const total = Number.isFinite(ms) ? Math.max(0, Math.floor(ms / 1000)) : 0;
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const two = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${two(m)}:${two(s)}` : `${two(m)}:${two(s)}`;
}

/** The editable text form of a timeline; the server parses it back into segments. */
export function segmentsToText(segments: readonly Segment[]): string {
  return segments
    .map((s) => {
      const time = s.startMs == null ? "" : `[${clock(s.startMs)}] `;
      const who = s.speaker ? `${s.speaker}: ` : "";
      return `${time}${who}${s.text}`;
    })
    .join("\n\n");
}

/** `datetime-local` input value (local time) for a timestamp; an invalid one gives the current time. */
export function toLocalInput(ms: number): string {
  const parsed = new Date(ms);
  const d = Number.isFinite(parsed.getTime()) ? parsed : new Date();
  const two = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}T${two(d.getHours())}:${two(d.getMinutes())}`;
}

/** Inverse of [`toLocalInput`]; null for an empty/invalid value. */
export function fromLocalInput(value: string): number | null {
  if (!value) {
    return null;
  }
  const ms = new Date(value).getTime();
  return Number.isFinite(ms) ? ms : null;
}

/**
 * Date and time of a meeting for the list and the header. A missing or out-of-range value (an old or damaged record)
 * gives "" instead of throwing, which would take the whole page down.
 */
export function meetingDateText(ms: number | null | undefined, lang: string): string {
  if (typeof ms !== "number" || !Number.isFinite(ms)) {
    return "";
  }
  try {
    return new Intl.DateTimeFormat(lang === "tr" ? "tr-TR" : undefined, { dateStyle: "medium", timeStyle: "short" }).format(new Date(ms));
  } catch {
    return "";
  }
}

/**
 * Text folded for "find in transcript": case, accents and the Turkish dotted/dotless i do not matter, so "ayse"
 * finds "Ayşe" and "istanbul" finds "İSTANBUL".
 */
export function foldText(text: string): string {
  return text
    .replace(/İ/gu, "i")
    .replace(/I/gu, "i")
    .replace(/ı/gu, "i")
    .normalize("NFD")
    .replace(/[\u0300-\u036f]/gu, "")
    .toLowerCase();
}

/** Live recordings label lines "You" (the microphone) and "Others" (the meeting app audio): shown in the UI language. */
export function speakerKey(speaker: string | null | undefined): "you" | "others" | null {
  return speaker === "You" ? "you" : speaker === "Others" ? "others" : null;
}

/** One non-empty trimmed entry per line, bullets dropped. */
export function linesOf(text: string): string[] {
  return text
    .split(/\r?\n/u)
    .map((l) => l.replace(/^\s*[-*\u2022]\s*/u, "").trim())
    .filter(Boolean);
}

export type ModelOption = { ref: string; name: string; providerName: string; free: boolean };

/** Concrete, usable models from `models.list` (skips the Auto and preset pseudo-entries). */
export function modelOptions(
  payload:
    | {
        models?: Array<{
          id?: string;
          name?: string;
          provider?: string;
          providerName?: string;
          available?: boolean;
          tags?: string[];
        }>;
      }
    | null
    | undefined,
): ModelOption[] {
  const out: ModelOption[] = [];
  for (const m of payload?.models ?? []) {
    const provider = m.provider ?? "";
    if (!m.id || !provider || provider === "polymind" || provider === "preset" || m.available === false) {
      continue;
    }
    // A model of a signed-in subscription (Claude Code, Codex, Gemini CLI) is not marked free: it has its own limits.
    const subscription = m.tags?.includes("subscription") === true || provider.endsWith("-cli");
    out.push({
      ref: `${provider}/${m.id}`,
      name: m.name || m.id,
      providerName: m.providerName || provider,
      free: m.tags?.includes("free") === true && !subscription,
    });
  }
  return out;
}

/** True when the summary was written before the transcript last changed. */
export function summaryIsStale(m: Pick<Meeting, "summary" | "transcriptUpdatedAt">): boolean {
  const s = m.summary;
  return !!s && typeof m.transcriptUpdatedAt === "number" && typeof s.generatedAt === "number" && s.source !== "manual" && m.transcriptUpdatedAt > s.generatedAt;
}

/**
 * The meeting another window (or a finished job) changed, from a `polymind.meetings.event` of kind "changed". Null for
 * every other event.
 */
export function changedMeetingOf(payload: unknown): { id: string; deleted: boolean } | null {
  const p = payload as { kind?: unknown; meetingId?: unknown; reason?: unknown } | null | undefined;
  return p?.kind === "changed" && typeof p.meetingId === "string" ? { id: p.meetingId, deleted: p.reason === "deleted" } : null;
}

/**
 * The saved recordings the user can choose from, newest first; empty when there is no choice. The newest needs no id
 * (the server takes it by default, `id` is then ""); an older one without an id cannot be named and is left out.
 */
export function savedAudioChoices(m: Pick<Meeting, "recordings">): (SavedAudio & { id: string; n: number })[] {
  const all = m.recordings ?? [];
  const out = all.map((a, i) => ({ ...a, id: a.id ?? "", n: i + 1 })).filter((a) => a.id !== "" || a.n === all.length);
  return out.length > 1 ? out.reverse() : [];
}

/** Comparable form of an action item: case, spacing, punctuation and a leading "Name:" do not matter. */
function itemKey(text: string): string {
  let t = foldText(text.trim());
  const colon = t.indexOf(": ");
  if (colon > 0 && t.slice(0, colon).split(/\s+/u).length <= 3) {
    t = t.slice(colon + 2);
  }
  return t
    .replace(/[^\p{L}\p{N}\s]/gu, "")
    .split(/\s+/u)
    .filter(Boolean)
    .join(" ");
}

/** Whether an action item with the same meaning is already on the list. */
export function isDuplicateItem(items: readonly Pick<ActionItem, "text">[], text: string): boolean {
  const k = itemKey(text);
  return !!k && items.some((a) => itemKey(a.text) === k);
}

/** Status of a meeting for the list chip. */
export function statusKey(
  m: Pick<MeetingRow, "status" | "segmentCount" | "hasSummary">,
): "recording" | "transcribing" | "failed" | "summarized" | "transcript" | "empty" {
  if (m.status === "recording") {
    return "recording";
  }
  if (m.status === "transcribing") {
    return "transcribing";
  }
  if (m.status === "failed") {
    return "failed";
  }
  if (m.hasSummary) {
    return "summarized";
  }
  return m.segmentCount > 0 ? "transcript" : "empty";
}

/** Reads a File as base64 (without the data-URL prefix). */
export function readAsBase64(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error("read failed"));
    reader.onload = () => {
      const result = String(reader.result ?? "");
      resolve(result.slice(result.indexOf(",") + 1));
    };
    reader.readAsDataURL(file);
  });
}

/** Saves text as a file through the browser. */
export function downloadText(filename: string, mime: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: `${mime};charset=utf-8` }));
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}

/** The best MediaRecorder mime type this webview can record, or undefined for the default. */
export function recorderMime(): string | undefined {
  if (typeof MediaRecorder === "undefined" || typeof MediaRecorder.isTypeSupported !== "function") {
    return undefined;
  }
  return ["audio/webm;codecs=opus", "audio/webm", "audio/mp4", "audio/ogg;codecs=opus"].find((t) =>
    MediaRecorder.isTypeSupported(t),
  );
}

export function extensionForMime(mime: string): string {
  if (mime.includes("mp4")) {
    return "m4a";
  }
  if (mime.includes("ogg")) {
    return "ogg";
  }
  return "webm";
}

/** The server's own upload limit for `polymind.meetings.transcribe` (feat_meetings.rs MAX_UPLOAD_BYTES). */
export const SERVER_UPLOAD_BYTES = 64 * 1024 * 1024;
/** Room for the JSON frame around the base64 audio (id, model, file name, language). */
const FRAME_OVERHEAD = 64 * 1024;

/**
 * The largest audio file that can be sent in one frame (S2-80). The audio goes as base64 (4 bytes per 3) inside one
 * WebSocket frame, and the gateway closes the connection (code 1006 in the browser) on a frame above its
 * `policy.maxPayload` (25 MiB on Polymind). So the real limit is the smaller of the two, checked before reading the file.
 */
export function audioUploadLimit(maxPayload: unknown): number {
  const frame = typeof maxPayload === "number" && Number.isFinite(maxPayload) && maxPayload > FRAME_OVERHEAD ? maxPayload : null;
  if (frame === null) {
    return SERVER_UPLOAD_BYTES;
  }
  return Math.min(SERVER_UPLOAD_BYTES, Math.floor(((frame - FRAME_OVERHEAD) * 3) / 4));
}

export type SummaryProgress = { state: "running" | "done" | "cancelled" | "failed"; part: number; parts: number };

/**
 * A summary progress event of this meeting (`polymind.meetings.event` with kind "summary", feat_meetings.rs
 * summary_progress): model call `part` of `parts` while running, or how it ended. Null for anything else.
 */
export function summaryProgressOf(payload: Record<string, unknown>, meetingId: string): SummaryProgress | null {
  if (payload.kind !== "summary" || payload.meetingId !== meetingId) {
    return null;
  }
  const state = payload.state;
  if (state !== "running" && state !== "done" && state !== "cancelled" && state !== "failed") {
    return null;
  }
  const n = (v: unknown) => (typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : 0);
  const parts = n(payload.parts);
  return { state, part: Math.min(n(payload.part), parts), parts };
}

/** "part 3/9" is worth showing only for a summary made of more than one model call. */
export function summaryPartShown(p: SummaryProgress | null): p is SummaryProgress {
  return p !== null && p.state === "running" && p.parts > 1 && p.part > 0;
}
