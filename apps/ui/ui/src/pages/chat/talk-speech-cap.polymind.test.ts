import { describe, expect, it, vi } from "vitest";

vi.mock("../../lib/speech-playback.runtime.ts", () => ({
  speechPlaybackBlob: () => new Blob(["x"]),
}));

import type { GatewayBrowserClient } from "../../api/gateway.ts";
import { synthesizeAndPlay } from "../../lib/speech-playback-queue.ts";
import { speechChunkLimit, TALK_SPEAK_MAX_CHARS } from "./talk-speech-cap.ts";

function longReply(): string {
  const sentences: string[] = [];
  for (let index = 0; index < 400; index += 1) {
    sentences.push(`Sentence number ${index} says something about the plan.`);
  }
  return `${sentences.join(" ")} THE-END`;
}

async function speak(method: "talk.speak" | "tts.speak", serverLimit: number | undefined, text: string) {
  const sent: string[] = [];
  const client = {
    request: async (_method: string, params: { text: string }) => {
      sent.push(params.text);
      return { audioBase64: "", mimeType: "audio/mpeg" };
    },
  } as unknown as GatewayBrowserClient;
  const limit = speechChunkLimit(method, serverLimit);
  await synthesizeAndPlay({
    client,
    method,
    text,
    maxTextLength: limit ?? 100_000,
    signal: new AbortController().signal,
    cancelled: new Promise<undefined>(() => {}),
    ready: undefined,
    current: () => true,
    play: async () => {},
  });
  return sent;
}

describe("talk.speak chunk cap (S2-184)", () => {
  it("caps talk.speak at 4,000 characters whatever the server limit", () => {
    expect(speechChunkLimit("talk.speak", undefined)).toBe(TALK_SPEAK_MAX_CHARS);
    expect(speechChunkLimit("talk.speak", 10_000)).toBe(TALK_SPEAK_MAX_CHARS);
    expect(speechChunkLimit("talk.speak", 1_500)).toBe(1_500);
    expect(speechChunkLimit("tts.speak", 10_000)).toBe(10_000);
    expect(speechChunkLimit("tts.speak", undefined)).toBeUndefined();
  });

  it("sends a long reply in pieces of at most 4,000 characters and keeps its end", async () => {
    const reply = longReply();
    expect(reply.length).toBeGreaterThan(3 * TALK_SPEAK_MAX_CHARS);
    const sent = await speak("talk.speak", 10_000, reply);
    expect(sent.length).toBeGreaterThan(1);
    for (const chunk of sent) {
      expect(chunk.length).toBeLessThanOrEqual(TALK_SPEAK_MAX_CHARS);
    }
    expect(sent.at(-1)?.endsWith("THE-END")).toBe(true);
    const squash = (value: string) => value.replace(/\s+/g, "");
    expect(squash(sent.join(""))).toBe(squash(reply));
  });
});
