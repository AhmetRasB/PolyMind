// POLYMIND: the per-call text cap for spoken replies (S2-66, S2-184).

/** feat_talk.rs MAX_SPEECH_CHARS: longer text sent to one talk.speak call is cut. */
export const TALK_SPEAK_MAX_CHARS = 4000;

/**
 * Polymind's talk.speak reads at most TALK_SPEAK_MAX_CHARS per call and cuts the rest, so a long reply
 * is split into smaller pieces that are all read. tts.speak keeps the limit the server gives.
 */
export function speechChunkLimit(
  speechMethod: "talk.speak" | "tts.speak",
  serverLimit: number | undefined,
): number | undefined {
  if (speechMethod !== "talk.speak") {
    return serverLimit;
  }
  return Math.min(serverLimit ?? TALK_SPEAK_MAX_CHARS, TALK_SPEAK_MAX_CHARS);
}
