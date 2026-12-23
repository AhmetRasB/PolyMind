// POLYMIND: runs the user stopped in this window (S1-32, S1-33, S2-152). The server marks a stopped message in the
// history, but not always and not at once: a reply whose text was complete arrives as a finished one, and a question
// without an answer gets its mark only with the next history load. This keeps the stopped runs of an open chat and puts
// the same marks the server uses on their messages, every time the message list is published.
import type { SessionProjectionEntry, SessionProjectionState } from "@openclaw/gateway-client/browser";
import { asNullableRecord } from "@openclaw/normalization-core/record-coerce";
import { extractTextCached } from "../../lib/chat/message-extract.ts";
import { transcriptRunId } from "./chat-thread-run-identity.ts";
import { copyLiveTerminalIdentity } from "./terminal-message-identity.ts";

type StoppedRun = {
  /** The run is over. Before that a message can still be followed by more text, so nothing is marked. */
  ended: boolean;
  /** Ids seen on the messages of the run: the history does not always name the run. */
  questionId?: string;
  answerId?: string;
};

const MAX_RUNS = 50;
const stoppedRuns = new WeakMap<object, Map<string, StoppedRun>>();
/** Questions marked here (and not by the server): the mark is taken back when an answer appears after all. */
const markedQuestions = new WeakSet<object>();

/** Records a stop the server accepted. `ended` is false while the run still has to report its end. */
export function rememberStoppedRun(owner: object, runId: string, ended: boolean): void {
  let runs = stoppedRuns.get(owner);
  if (!runs) {
    runs = new Map();
    stoppedRuns.set(owner, runs);
  }
  const known = runs.get(runId);
  runs.set(runId, { ...known, ended: ended || known?.ended === true });
  if (runs.size > MAX_RUNS) {
    runs.delete(runs.keys().next().value!);
  }
}

export function isStoppedRun(owner: object, runId: string): boolean {
  return stoppedRuns.get(owner)?.has(runId) === true;
}

export function forgetStoppedRun(owner: object, runId: string): void {
  stoppedRuns.get(owner)?.delete(runId);
}

/** The projection with the messages of stopped runs marked; the same object when nothing changes. */
export function markStoppedReplies(
  owner: object & { chatRunId?: string | null },
  projection: SessionProjectionState,
): SessionProjectionState {
  const runs = stoppedRuns.get(owner);
  if (!runs?.size) {
    return projection;
  }
  const entries = [...projection.entries];
  let changed = false;
  const replace = (index: number, message: Record<string, unknown>) => {
    entries[index] = { ...entries[index]!, message };
    changed = true;
  };
  for (const [runId, run] of runs) {
    if (!run.ended) {
      continue;
    }
    const question = entries.findLastIndex((entry) => isQuestionOf(entry, runId, run));
    const lastQuestion = entries.findLastIndex((entry) => entry.identity?.role === "user");
    if (question >= 0 && question === lastQuestion && owner.chatRunId && owner.chatRunId !== runId) {
      // the same question is being answered again
      runs.delete(runId);
      const message = asNullableRecord(entries[question]!.message)!;
      if (markedQuestions.has(message)) {
        replace(question, withoutMark(message));
      }
      continue;
    }
    const answer = findAnswer(entries, runId, run, question);
    if (answer >= 0) {
      const entry = entries[answer]!;
      run.answerId = entry.identity?.id ?? run.answerId;
      const message = asNullableRecord(entry.message)!;
      if (asNullableRecord(message.openclawAbort)?.aborted !== true) {
        const marked = { ...message, stopReason: "aborted", openclawAbort: { aborted: true, runId } };
        copyLiveTerminalIdentity(message, marked);
        replace(answer, marked);
      }
    }
    if (question >= 0) {
      const entry = entries[question]!;
      run.questionId = entry.identity?.id ?? run.questionId;
      const message = asNullableRecord(entry.message)!;
      if (answer < 0 && message.polymindUnanswered === undefined) {
        const marked = { ...message, polymindUnanswered: "stopped" };
        copyLiveTerminalIdentity(message, marked);
        markedQuestions.add(marked);
        replace(question, marked);
      } else if (answer >= 0 && markedQuestions.has(message)) {
        replace(question, withoutMark(message));
      }
    }
  }
  return changed
    ? { ...projection, entries, messages: entries.map((entry) => entry.message) }
    : projection;
}

function withoutMark(message: Record<string, unknown>): Record<string, unknown> {
  const { polymindUnanswered: _mark, ...rest } = message;
  copyLiveTerminalIdentity(message, rest);
  return rest;
}

function isQuestionOf(entry: SessionProjectionEntry, runId: string, run: StoppedRun): boolean {
  const identity = entry.identity;
  if (identity?.role !== "user" || !asNullableRecord(entry.message)) {
    return false;
  }
  const ownRun = identity.sendId ?? identity.runId ?? entry.pendingRunId;
  return ownRun ? ownRun === runId : Boolean(run.questionId && identity.id === run.questionId);
}

/** The reply the run ended with: its last message, unless that is a tool call or a tool result. */
function findAnswer(
  entries: readonly SessionProjectionEntry[],
  runId: string,
  run: StoppedRun,
  question: number,
): number {
  for (let index = entries.length - 1; index > question; index--) {
    const entry = entries[index]!;
    const entryRun = transcriptRunId(entry.message) ?? entry.identity?.runId;
    const nextQuestion = entries.findIndex((e, i) => i > question && e.identity?.role === "user");
    const inTurn = question >= 0 && (nextQuestion < 0 || index < nextQuestion);
    const own = entryRun
      ? entryRun === runId
      : inTurn || Boolean(run.answerId && entry.identity?.id === run.answerId);
    if (!own || entry.identity?.role === "user") {
      continue;
    }
    const message = asNullableRecord(entry.message);
    const callsTool =
      Array.isArray(message?.content) &&
      message.content.some((block) => asNullableRecord(block)?.type === "toolCall");
    return entry.identity?.role === "assistant" && !callsTool && extractTextCached(message)?.trim()
      ? index
      : -1;
  }
  return -1;
}
