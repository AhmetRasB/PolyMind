import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));
vi.mock("../../lib/format.ts", () => ({
  formatCompactTokenCount: (n: number) => (n >= 1000 ? `${Math.round(n / 100) / 10}K` : String(n)),
}));

import { answerStatsText, answerStatsTitle, groupAnswerStats } from "./answer-stats.ts";

const answer = {
  role: "assistant",
  provider: "openrouter",
  model: "deepseek/r1:free",
  usage: { input: 1200, output: 300, totalTokens: 1500 },
  polymindStats: { durationMs: 3500, ttftMs: 500, tokensPerSecond: 100 },
};

describe("answer stats in the message footer (S1-36)", () => {
  it("shows provider/model, tokens, time to first token and tokens per second", () => {
    const s = groupAnswerStats([{ message: { role: "user" } }, { message: answer }])!;
    expect(s).toEqual({
      model: "openrouter/deepseek/r1:free",
      input: 1200,
      output: 300,
      ttftMs: 500,
      tokensPerSecond: 100,
    });
    locale.value = "en";
    expect(answerStatsText(s)).toBe("openrouter/deepseek/r1:free · 1.5K tokens · first token 500 ms · 100 tok/s");
    expect(answerStatsTitle(s)).toBe("Answered by openrouter/deepseek/r1:free. Tokens: 1200 in, 300 out.");
    locale.value = "tr";
    expect(answerStatsText(s)).toBe("openrouter/deepseek/r1:free · 1.5K token · ilk token 500 ms · 100 token/sn");
    locale.value = "en";
  });

  it("sums tokens over a tool loop and keeps the last model and speed", () => {
    const s = groupAnswerStats([
      { message: { ...answer, polymindStats: { durationMs: 900, ttftMs: 2100, tokensPerSecond: 7 } } },
      { message: { role: "toolResult" } },
      { message: { ...answer, provider: "groq", model: "llama", usage: { input: 10, output: 5 } } },
    ])!;
    expect(s.model).toBe("groq/llama");
    expect(s.input + s.output).toBe(1515);
    expect(answerStatsText(s)).toBe("groq/llama · 1.5K tokens · first token 500 ms · 100 tok/s");
  });

  it("does not double the provider and is null for answers with nothing to show", () => {
    const s = groupAnswerStats([{ message: { role: "assistant", provider: "nvidia", model: "nvidia/nemo" } }])!;
    expect(answerStatsText(s)).toBe("nvidia/nemo");
    expect(groupAnswerStats([{ message: { role: "assistant", content: [] } }])).toBeNull();
    expect(groupAnswerStats([{ message: null }])).toBeNull();
  });
});
