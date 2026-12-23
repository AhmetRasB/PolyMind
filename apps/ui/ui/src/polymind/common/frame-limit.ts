// POLYMIND: how much audio one request may carry. Meetings and Talk send it as base64 inside one WebSocket frame.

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

/** `policy.maxPayload` of the gateway's hello, as the snapshot holds it. */
export function helloMaxPayload(hello: unknown): unknown {
  return (hello as { policy?: { maxPayload?: unknown } } | null | undefined)?.policy?.maxPayload;
}
