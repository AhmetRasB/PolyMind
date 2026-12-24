// Keeps the open phone chat equal to the transcript on the computer: what a (re)load of `chat.history` shows, and when
// the transcript was replaced (a retry in place, a restored checkpoint, a reset), so the page has to load it again.
import { linesFromHistory, type ChatLine, type ChatModel } from "../../remote/chat-model.ts";

/** The parts of a `chat.history` answer this page reads. */
export type ChatHistory = {
  /** Changes each time the transcript is replaced and not only added to. */
  sessionId?: string;
  messages?: Array<{ __openclaw?: { id?: string; idempotencyKey?: string } } & Record<string, unknown>>;
  /** Messages that wait for the running reply. */
  pendingInputs?: { items?: Array<{ runId?: string }> };
  /** The reply being written now. */
  inFlightRun?: { runId?: string; text?: string; textThroughEventSeq?: number };
};

export type GatewayEvent = readonly [event: string, payload: unknown];

/** True for the event that says the transcript of `sessionKey` is not the one loaded as `loadedId` any more. */
export function transcriptReplaced(sessionKey: string, loadedId: string | null, event: string, payload: unknown): boolean {
  const p = payload as { sessionKey?: unknown; sessionId?: unknown; reason?: unknown } | null;
  if (event !== "sessions.changed" || p?.sessionKey !== sessionKey) return false;
  if (loadedId && typeof p.sessionId === "string") return p.sessionId !== loadedId;
  return p.reason === "rewind" || p.reason === "reset";
}

/** `model.apply`, for a stored answer that a history load already showed: its streaming line goes away instead of becoming a copy. */
export function applyEvent(model: ChatModel, event: string, payload: unknown): boolean {
  const p = payload as { sessionKey?: unknown; runId?: unknown; state?: unknown; message?: { __openclaw?: { id?: string } } } | null;
  const id = p?.message?.__openclaw?.id;
  if (event === "chat" && p?.sessionKey === model.sessionKey && id && p.state !== "delta" && model.lines.some((l) => l.key === id)) {
    model.lines = model.lines.filter((l) => l.key !== `run:${String(p.runId)}`);
  }
  return model.apply(event, payload);
}

/**
 * Shows a loaded history. `missed` are the events that came while it was loading: the answer may be older than they are.
 * `unanswered` are the ids of own messages whose `chat.send` has no answer yet.
 */
export function applyHistory(model: ChatModel, hist: ChatHistory | null | undefined, missed: readonly GatewayEvent[], unanswered: ReadonlySet<string>): void {
  const messages = Array.isArray(hist?.messages) ? hist.messages : [];
  const stored = new Set(messages.map((m) => (m?.__openclaw?.idempotencyKey ?? "").replace(/:user$/, "")));
  const queued = new Set((hist?.pendingInputs?.items ?? []).map((i) => i?.runId));
  // An own message that is not in the transcript yet stays on screen while it waits.
  const waiting: ChatLine[] = model.lines.filter((l) => l.state === "sending" && !!l.runId && !stored.has(l.runId) && (unanswered.has(l.runId) || queued.has(l.runId)));
  const run = hist?.inFlightRun;
  // Notices are not part of the transcript: those of the reply being written stay, above it.
  const notices = run?.runId ? model.lines.filter((l) => l.role === "notice" && l.runId === run.runId) : [];
  model.reset(linesFromHistory(messages as never));
  if (run?.runId) {
    model.activeRunId = run.runId;
    model.lines.push(...notices);
    if (run.text) model.lines.push({ key: `run:${run.runId}`, role: "assistant", text: run.text, state: "streaming", runId: run.runId });
  }
  model.lines.push(...waiting);
  for (const [event, payload] of missed) {
    const p = payload as { runId?: unknown; state?: unknown; seq?: unknown } | null;
    const old = event === "chat" && p?.state === "delta" && p.runId === run?.runId && typeof p?.seq === "number" && p.seq <= (run?.textThroughEventSeq ?? -1);
    if (!old) applyEvent(model, event, payload);
  }
}
