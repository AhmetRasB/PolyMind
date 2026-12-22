// Pairing from the phone side (docs/REMOTE_ACCESS.md section 4).
//
//  QR / pasted link:  https://<app host>/p#<relay>.<pair_id>.<desktop_static_pub>.<psk>   -> Noise XXpsk3, desktop key pinned from the link
//  Short code:        10 characters shown on the desktop                                   -> Noise XX, 6-digit comparison number
//
// The #fragment holds the psk. It is parsed locally by the Rust code, it is never sent to any server, never logged and
// `takeFragmentFromLocation` removes it from the address bar and history right away.
//
// Completion signal (pm-remote): one sealed JSON `{"polymind":"pairing","status":"approved|denied|cancelled|waiting"}` then
// CLOSE(NORMAL); `waiting` is a keep-alive. Fallback for older desktops: the first other DATA frame (gateway challenge) or
// a bare CLOSE(NORMAL) counts as "approved". Any other CLOSE (REVOKED, UNAUTHORIZED, NOT_FOUND, RATE_LIMITED, ...) or the 5 minute offer TTL is a failure.
// The pairing session is then closed on purpose: normal use opens a fresh IK session, which also proves that the desktop
// stored this phone's key.
import { FrameType, b64u, equalBytes, fromB64u, toHex, type ProtoModule } from "./proto.ts";
import { hexToId, runInitiatorHandshake, closeKindOfFrame } from "./noise-bridge.ts";
import { RelayConnection, RelayConnectError, defaultWsFactory, type WsFactory } from "./relay-connection.ts";
import { relayOriginForHost, relayWsUrl, type RelayClient } from "./relay-client.ts";
import type { PhoneIdentity } from "./device.ts";
import type { PinnedComputer } from "./key-store.ts";
import type { CloseKind } from "./reconnect.ts";

export type ParsedLink = {
  relayHost: string;
  relayOrigin: string;
  pairIdHex: string;
  desktopStaticPub: Uint8Array;
  psk: Uint8Array;
};

/** Strictly parse a QR URL or a bare fragment. Throws `PAIRING_BAD_URL` (from the Rust parser) on anything off. */
export function parsePairingLink(proto: ProtoModule, text: string): ParsedLink {
  const t = text.trim();
  const offer = t.startsWith("#") || !t.includes("://") ? proto.PairingOffer.parseFragment(t) : proto.PairingOffer.parseUrl(t);
  try {
    return {
      relayHost: offer.relay,
      relayOrigin: relayOriginForHost(offer.relay),
      pairIdHex: toHex(offer.pairId),
      desktopStaticPub: offer.desktopStaticPub,
      psk: offer.psk,
    };
  } finally {
    offer.free();
  }
}

/** Read the pairing fragment once and remove it from the address bar, history and referrer surface. */
export function takeFragmentFromLocation(loc: Location = location, hist: History = history): string | null {
  if (!/^\/p\/?$/.test(loc.pathname)) return null;
  const frag = loc.hash;
  if (!frag || frag.length < 2) return null;
  hist.replaceState(null, "", "/");
  return frag;
}

export function normalizeShortCode(proto: ProtoModule, input: string): string | null {
  return proto.normalizeShortCode(input) ?? null;
}

export type PairStep = "lookup" | "connecting" | "handshake" | "confirm" | "approved";
export type PairProgress = { step: PairStep; sas?: string; computerName?: string };

export class PairError extends Error {
  constructor(
    readonly code: string,
    readonly kind: CloseKind | null = null,
  ) {
    super(code);
    this.name = "PairError";
  }
}

/** Status word of the desktop's sealed pairing message, or null when the bytes are something else. */
export function parsePairingStatus(plain: Uint8Array): "approved" | "denied" | "cancelled" | "waiting" | null {
  try {
    const v = JSON.parse(new TextDecoder().decode(plain)) as { polymind?: unknown; status?: unknown };
    if (v && v.polymind === "pairing" && (v.status === "approved" || v.status === "denied" || v.status === "cancelled" || v.status === "waiting")) return v.status;
  } catch {
    /* not JSON: a gateway frame */
  }
  return null;
}

export const PAIR_WAIT_MS = 5 * 60 * 1000;

export type PairArgs = {
  proto: ProtoModule;
  client: RelayClient;
  identity: PhoneIdentity;
  origin: string;
  input: { kind: "link"; link: ParsedLink } | { kind: "code"; code: string };
  onProgress?: (p: PairProgress) => void;
  signal?: AbortSignal;
  wsFactory?: WsFactory;
  waitMs?: number;
  now?: () => number;
};

export async function pairPhone(a: PairArgs): Promise<PinnedComputer> {
  const { proto, client, identity } = a;
  const now = a.now ?? Date.now;
  a.onProgress?.({ step: "lookup" });
  const lookup =
    a.input.kind === "link" ? await client.lookupOffer({ pair_id: a.input.link.pairIdHex }) : await client.lookupOffer({ short_code: a.input.code });
  const desktopX = fromB64u(lookup.desktop_x25519_pub);
  const desktopEd = fromB64u(lookup.desktop_ed25519_pub);
  if (a.input.kind === "link" && !equalBytes(desktopX, a.input.link.desktopStaticPub)) throw new PairError("KEY_MISMATCH");
  // Cancelled while the lookup ran: do not open a pairing session the desktop would then ask its user about.
  if (a.signal?.aborted) throw new PairError("PAIR_ABORTED", "local");
  a.onProgress?.({ step: "connecting", computerName: lookup.desktop_name });

  const conn = await RelayConnection.open({
    proto,
    url: relayWsUrl(a.origin, "phone"),
    deviceId: identity.deviceId,
    ed25519Seed: identity.keys.ed25519Seed,
    wsFactory: a.wsFactory ?? defaultWsFactory,
    now,
  }).catch((e) => {
    throw e instanceof RelayConnectError ? new PairError("RELAY_" + e.kind.toUpperCase().replace("-", "_"), e.kind) : e;
  });
  if (a.signal?.aborted) {
    conn.close(1000, "cancelled");
    throw new PairError("PAIR_ABORTED", "local");
  }
  const onAbort = () => conn.close(1000, "cancelled");
  a.signal?.addEventListener("abort", onAbort);
  a.onProgress?.({ step: "handshake", computerName: lookup.desktop_name });

  try {
    const est = await runInitiatorHandshake({
      proto,
      conn,
      pattern: a.input.kind === "link" ? "XXpsk3" : "XX",
      localPrivate: identity.keys.x25519Private,
      target: { kind: 1, id: hexToId(lookup.pair_id) },
      ...(a.input.kind === "link" ? { remotePub: a.input.link.desktopStaticPub, psk: a.input.link.psk } : {}),
    }).catch((e) => {
      throw e instanceof RelayConnectError ? new PairError(e.kind === "unauthorized" ? "KEY_MISMATCH" : "HANDSHAKE_" + e.kind.toUpperCase().replace("-", "_"), e.kind) : e;
    });

    // Both patterns end with the desktop key the relay told us about, or the handshake must be refused.
    if (!equalBytes(est.remoteStatic, desktopX)) {
      conn.send(FrameType.CLOSE, est.sid, new Uint8Array([2]));
      est.session.free();
      throw new PairError("KEY_MISMATCH");
    }
    a.onProgress?.({ step: "confirm", ...(est.sas ? { sas: est.sas } : {}), computerName: lookup.desktop_name });

    const approved = await new Promise<void>((resolve, reject) => {
      const deadline = setTimeout(() => reject(new PairError("PAIR_TIMEOUT", "timeout")), a.waitMs ?? PAIR_WAIT_MS);
      const done = (err?: PairError) => {
        clearTimeout(deadline);
        conn.onFrame = () => {};
        conn.onClose = () => {};
        err ? reject(err) : resolve();
      };
      // The desktop (pm-remote) reports the outcome as one sealed JSON message, then closes normally:
      //   {"polymind":"pairing","status":"approved"|"denied"|"cancelled"|"waiting", ...}   ("waiting" is a keep-alive every 20 s)
      // Fallback for older desktops: the first other DATA frame (gateway challenge) or a plain CLOSE(NORMAL) means approved.
      let decided: "approved" | "denied" | "cancelled" | null = null;
      const handle = (f: { type: number; sid: Uint8Array; payload: Uint8Array }) => {
        if (f.type === FrameType.CLOSE) {
          const kind = closeKindOfFrame(f.payload);
          if (decided === "denied") return done(new PairError("PAIR_DENIED", "revoked"));
          if (decided === "cancelled") return done(new PairError("PAIR_CANCELLED", "normal"));
          return done(kind === "normal" ? undefined : new PairError(kind === "revoked" || kind === "unauthorized" ? "PAIR_DENIED" : "PAIR_FAILED_" + kind.toUpperCase().replace("-", "_"), kind));
        }
        if (f.type === FrameType.DATA) {
          let plain: Uint8Array | null | undefined;
          try {
            plain = est.session.open(f.payload);
          } catch {
            return done(new PairError("PAIR_FAILED_PROTOCOL", "protocol"));
          }
          if (!plain) return; // not the last chunk of a message yet
          const status = parsePairingStatus(plain);
          if (status === "waiting") return;
          if (status === "denied") return void (decided = "denied"), done(new PairError("PAIR_DENIED", "revoked"));
          if (status === "cancelled") return void (decided = "cancelled"), done(new PairError("PAIR_CANCELLED", "normal"));
          done(); // approved, or a gateway frame from an older desktop
        }
      };
      const onClose = (info: { kind: CloseKind }) => done(new PairError(info.kind === "revoked" ? "PAIR_DENIED" : "PAIR_FAILED_" + info.kind.toUpperCase().replace("-", "_"), info.kind));
      for (const f of est.early) handle(f);
      conn.onFrame = handle;
      conn.onClose = onClose;
      // The relay socket may have closed between the handshake and here (done() is a no-op once a frame above settled it).
      if (conn.closed) onClose(conn.closeInfo ?? { kind: "network" });
    });
    void approved;
    a.onProgress?.({ step: "approved", computerName: lookup.desktop_name });
    try {
      conn.send(FrameType.CLOSE, est.sid, new Uint8Array([0]));
    } catch {
      /* the desktop may have closed first */
    }
    est.session.free();
    return {
      id: lookup.desktop_device_id,
      name: lookup.desktop_name,
      x25519Pub: b64u(desktopX),
      ed25519Pub: b64u(desktopEd),
      pairedAt: now(),
    };
  } finally {
    a.signal?.removeEventListener("abort", onAbort);
    conn.close(1000, "pairing finished");
  }
}
