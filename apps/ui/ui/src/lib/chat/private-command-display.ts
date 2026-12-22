import type { SessionProjectionEntry } from "@openclaw/gateway-client/browser";
import {
  readPrivateCommandDisplay,
  removePrivateCommandDisplay,
  retainPrivateCommandEntries,
} from "../../../../src/shared/private-command-display.js";
import {
  readPairingQrContent,
  removePairingQrContent,
  retainPairingQrEntries,
} from "./pairing-qr.ts";

export function hasPrivateChatDisplay(message: unknown): boolean {
  return (
    readPrivateCommandDisplay(message) !== undefined || readPairingQrContent(message).length > 0
  );
}

export function removePrivateChatDisplay(message: unknown): unknown {
  return removePairingQrContent(removePrivateCommandDisplay(message));
}

export function retainPrivateChatEntries(
  previous: readonly SessionProjectionEntry[],
  incoming: readonly SessionProjectionEntry[],
): readonly SessionProjectionEntry[] {
  return retainPolymindNotes(
    previous,
    retainPrivateCommandEntries(
      previous,
      retainPairingQrEntries(previous, incoming),
      removePrivateChatDisplay,
    ),
  );
}

// POLYMIND: answers of slash commands (/help, /model, usage hints, "nothing to stop") are not stored in the
// transcript, so a history refresh used to wipe them as soon as the next message was sent. They are marked
// (`__polymindNote`) and kept in place, by time, until the chat itself changes (another chat, /clear, /new).
export function isPolymindNote(message: unknown): boolean {
  return Boolean(message && typeof message === "object" && (message as { __polymindNote?: unknown }).__polymindNote === true);
}

function timestampOf(message: unknown): number | undefined {
  const t = message && typeof message === "object" ? (message as { timestamp?: unknown }).timestamp : undefined;
  return typeof t === "number" ? t : undefined;
}

function retainPolymindNotes(
  previous: readonly SessionProjectionEntry[],
  incoming: readonly SessionProjectionEntry[],
): readonly SessionProjectionEntry[] {
  const kept = new Set(incoming.map((entry) => entry.message));
  const lost = previous.filter((entry) => isPolymindNote(entry.message) && !kept.has(entry.message));
  if (lost.length === 0) {
    return incoming;
  }
  const out = [...incoming];
  for (const entry of lost) {
    const at = timestampOf(entry.message);
    const index = at === undefined ? -1 : out.findIndex((other) => (timestampOf(other.message) ?? -Infinity) > at);
    out.splice(index < 0 ? out.length : index, 0, entry);
  }
  return out;
}
