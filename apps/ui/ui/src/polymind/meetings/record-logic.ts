// POLYMIND: pure helpers of the live recording panel (no gateway, no DOM) so they can be unit tested.
import type { Segment } from "./logic.ts";

export type Level = { rms: number; peak: number; live: boolean };
export type RecState = "idle" | "recording" | "paused" | "finalizing";
export type RecStatus = {
  state: RecState;
  stage?: string;
  meetingId?: string;
  title?: string;
  elapsedMs?: number;
  levels?: { mic?: Level | null; system?: Level | null } | null;
  sources?: string[];
  pending?: number;
  segments?: number;
  failed?: number;
  lastError?: string | null;
  model?: string | null;
  scripted?: boolean;
  problems?: Array<{ source: string; message: string; kind: string }>;
  consent?: boolean;
  detected?: Detected[];
};
export type Detected = { id: string; app: string; kind: string; detectedAt: number; reason: string };
export type PermState = "granted" | "denied" | "undetermined" | "unsupported";
export type Perm = { state: PermState; hint?: string | null; settingsUrl?: string | null };
export type PermReport = { platform: string; mic: Perm; system: Perm; consent?: { confirmed: boolean } };
export type RecDevices = {
  platform: string;
  fake: boolean;
  mics: Array<{ id: string; name: string; isDefault: boolean }>;
  system: { supported: boolean; reason?: string | null; method: string };
  stt: { models: Array<{ ref: string; name: string; free: boolean; local: boolean }>; auto?: string | null };
};
export type RecSettings = {
  detectProcesses: boolean;
  detectBrowsers: boolean;
  autoSummarize: boolean;
  sttModel: string;
  finalModel: string;
  language: string;
  micDevice: string;
  sources: string[];
};

/** RMS 0..1 -> meter percent on a dB scale (-60 dB = empty, 0 dB = full). */
export function levelPercent(rms: number | undefined | null): number {
  if (!rms || !Number.isFinite(rms) || rms <= 0) {
    return 0;
  }
  const db = 20 * Math.log10(Math.max(rms, 1e-5));
  return Math.round(Math.min(1, Math.max(0, (db + 60) / 60)) * 100);
}

/**
 * Applies a server `segment` event to the local transcript. The server inserts by time, so the event carries the index
 * and the new count; when the local list does not match (a missed event) the caller must reload the meeting.
 */
export function applySegmentEvent(
  segments: readonly Segment[],
  event: { index: number; segment: Segment; segmentCount: number },
): { segments: Segment[]; reload: boolean } {
  // The event comes off the wire: a malformed one (no text, a non-integer index) means "reload", never a crash or a
  // segment spliced in at the wrong place.
  const seg = event.segment as Partial<Segment> | null | undefined;
  const wellFormed = !!seg && typeof seg === "object" && typeof seg.text === "string" && Number.isInteger(event.index);
  if (!wellFormed || segments.length + 1 !== event.segmentCount || event.index < 0 || event.index > segments.length) {
    return { segments: [...segments], reload: true };
  }
  const next = [...segments];
  next.splice(event.index, 0, event.segment);
  return { segments: next.map((s, i) => ({ ...s, seq: i })), reload: false };
}

/** Which of the wanted sources have a permission problem the user can fix. */
export function permissionProblems(
  report: PermReport | null,
  wantMic: boolean,
  wantSystem: boolean,
): Array<{ source: "mic" | "system"; state: PermState; hint: string }> {
  const out: Array<{ source: "mic" | "system"; state: PermState; hint: string }> = [];
  if (!report) {
    return out;
  }
  if (wantMic && report.mic.state === "denied") {
    out.push({ source: "mic", state: "denied", hint: report.mic.hint ?? "" });
  }
  if (wantSystem && report.system.state === "denied") {
    out.push({ source: "system", state: "denied", hint: report.system.hint ?? "" });
  }
  return out;
}

/** True when nothing needs the user's attention before recording (undetermined is fine: the OS asks on first use). */
export function permissionsReady(report: PermReport | null, wantMic: boolean, wantSystem: boolean): boolean {
  return permissionProblems(report, wantMic, wantSystem).length === 0;
}

export function systemUsable(devices: RecDevices | null): boolean {
  return devices?.system.supported === true;
}

export function isThisMeeting(status: RecStatus | null, meetingId: string): boolean {
  return !!status && status.state !== "idle" && status.meetingId === meetingId;
}

export function isBusyElsewhere(status: RecStatus | null, meetingId: string): boolean {
  return !!status && status.state !== "idle" && status.meetingId !== meetingId;
}

export function stageKey(stage: string | undefined): "stopping" | "transcribing" | "saving" | "retranscribing" | "summarizing" {
  switch (stage) {
    case "transcribing":
    case "saving":
    case "retranscribing":
    case "summarizing":
      return stage;
    default:
      return "stopping";
  }
}

/** A server reason as a sentence inside a longer note: trimmed, with a closing full stop when it has none. */
export function sentence(text: string | null | undefined): string {
  const t = String(text ?? "").trim();
  if (!t) {
    return "";
  }
  return /[.!?…]$/u.test(t) ? t : `${t}.`;
}

/** Whether a source's meter should read as "no sound yet" (it is on, data flows, but it is silent). */
export function isSilent(level: Level | null | undefined): boolean {
  return !!level && level.live && level.peak < 0.002;
}

/** The meeting-app name for a toast, from the first detection that is not snoozed by the user. */
export function detectionToast(list: readonly Detected[] | undefined, shown: ReadonlySet<string>): Detected | null {
  return list?.find((d) => !shown.has(d.id)) ?? null;
}
