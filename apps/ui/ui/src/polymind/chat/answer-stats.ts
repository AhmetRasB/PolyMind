// POLYMIND: the visible footer line of an answer: which provider/model answered, how many tokens it used, the time to
// the first token and the generation speed. The server puts `provider`, `model`, `usage` and `polymindStats`
// ({durationMs, ttftMs?, tokensPerSecond?}) on every assistant message, live and in the history.
import { formatCompactTokenCount } from "../../lib/format.ts";
import { ct } from "./i18n.ts";
import { displayModelRef } from "./titles.ts";

export type AnswerStats = {
  /** "provider/model", or "" when the message names none. */
  model: string;
  input: number;
  output: number;
  ttftMs: number | null;
  tokensPerSecond: number | null;
};

const num = (v: unknown): number | null => (typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : null);
const str = (v: unknown) => (typeof v === "string" ? v.trim() : "");

function statsOf(message: unknown): AnswerStats | null {
  const m = message as Record<string, unknown> | null;
  if (!m || m.role !== "assistant") {
    return null;
  }
  const provider = str(m.provider);
  const name = str(m.model);
  const model = name ? displayModelRef(provider && !name.startsWith(`${provider}/`) ? `${provider}/${name}` : name) : "";
  const usage = m.usage as Record<string, unknown> | null | undefined;
  const stats = m.polymindStats as Record<string, unknown> | null | undefined;
  const input = num(usage?.input) ?? 0;
  const output = num(usage?.output) ?? 0;
  const ttftMs = num(stats?.ttftMs);
  const tokensPerSecond = num(stats?.tokensPerSecond);
  if (!model && !input && !output && ttftMs === null && tokensPerSecond === null) {
    return null;
  }
  return { model, input, output, ttftMs, tokensPerSecond };
}

/**
 * Stats of a message group: the model and speed of its last answer, tokens summed over every answer (a tool loop
 * makes several model calls). Null when no answer carries any of them.
 */
export function groupAnswerStats(messages: readonly { message: unknown }[]): AnswerStats | null {
  let out: AnswerStats | null = null;
  for (const { message } of messages) {
    const s = statsOf(message);
    if (!s) {
      continue;
    }
    out = out
      ? {
          model: s.model || out.model,
          input: out.input + s.input,
          output: out.output + s.output,
          ttftMs: s.ttftMs ?? out.ttftMs,
          tokensPerSecond: s.tokensPerSecond ?? out.tokensPerSecond,
        }
      : s;
  }
  return out;
}

function seconds(ms: number): string {
  return ms < 1000 ? `${Math.round(ms)} ms` : `${(ms / 1000).toFixed(1)} s`;
}

/** "openrouter/x · 1.5K tokens · first token 0.5 s · 100 tok/s" in the UI language (parts that are known). */
export function answerStatsText(s: AnswerStats): string {
  const parts: string[] = [];
  if (s.model) {
    parts.push(s.model);
  }
  const total = s.input + s.output;
  if (total > 0) {
    parts.push(ct("msg.tokens", { count: formatCompactTokenCount(total) }));
  }
  if (s.ttftMs !== null) {
    parts.push(ct("stats.ttft", { time: seconds(s.ttftMs) }));
  }
  if (s.tokensPerSecond !== null && s.tokensPerSecond > 0) {
    parts.push(ct("stats.rate", { rate: String(Math.round(s.tokensPerSecond * 10) / 10) }));
  }
  return parts.join(" · ");
}

/** Tooltip with the input/output split. */
export function answerStatsTitle(s: AnswerStats): string {
  return ct("stats.title", { model: s.model || "?", input: s.input, output: s.output });
}
