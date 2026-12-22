// Noise handshake over a relay session (docs/REMOTE_CONTRACTS.md 1.4 and 2.9). The phone is always the initiator.
import { FrameType, fromHex, type NoisePattern, type ProtoModule, type ProtoSession } from "./proto.ts";
import { RelayConnectError, type RelayConnection, type RxFrame } from "./relay-connection.ts";
import { classifyCloseReason, type CloseKind } from "./reconnect.ts";

export const HANDSHAKE_TIMEOUT_MS = 20_000;

export type HandshakeArgs = {
  proto: ProtoModule;
  conn: RelayConnection;
  pattern: NoisePattern;
  localPrivate: Uint8Array;
  /** target_kind 0 = desktop device id (IK), 1 = pair_id raw 16 bytes (XXpsk3, XX) */
  target: { kind: 0 | 1; id: Uint8Array };
  remotePub?: Uint8Array;
  psk?: Uint8Array;
  sid?: Uint8Array;
  timeoutMs?: number;
};

export type Established = {
  session: ProtoSession;
  sid: Uint8Array;
  remoteStatic: Uint8Array;
  /** 6-digit comparison number for XX and XXpsk3, null for IK */
  sas: string | null;
  /** frames that arrived right behind the handshake: replay them into the real handler */
  early: RxFrame[];
};

export function closeKindOfFrame(payload: Uint8Array): CloseKind {
  return classifyCloseReason(payload[0] ?? 5);
}

export async function runInitiatorHandshake(a: HandshakeArgs): Promise<Established> {
  const { proto, conn } = a;
  const sid = a.sid ?? proto.randomSid();
  const kp = proto.Keypair.fromPrivate(a.localPrivate);
  let hs;
  try {
    hs = proto.Handshake.initiator(a.pattern, kp, a.remotePub ?? null, a.psk ?? null);
  } finally {
    kp.free();
  }
  const m1 = hs.writeMessage(new Uint8Array(0));
  const open = new Uint8Array(1 + 16 + m1.length);
  open[0] = a.target.kind;
  open.set(a.target.id, 1);
  open.set(m1, 17);

  return new Promise<Established>((resolve, reject) => {
    const early: RxFrame[] = [];
    let state: "wait-accept" | "done" = "wait-accept";
    const sidEq = (s: Uint8Array) => s.length === sid.length && s.every((b, i) => b === sid[i]);
    const settle = (err: RelayConnectError | null, ok?: Established) => {
      if (state === "done") return;
      state = "done";
      clearTimeout(timer);
      // On success, frames behind ACCEPT keep going into `early` until the caller installs its handler; a close in that gap
      // stays readable as `conn.closed` / `conn.closeInfo`.
      conn.onFrame = err ? () => {} : (g) => early.push(g);
      conn.onClose = () => {};
      if (err) {
        try {
          hs.free();
        } catch {
          /* consumed */
        }
        reject(err);
      } else resolve(ok!);
    };
    const timer = setTimeout(() => settle(new RelayConnectError("timeout", 0, "noise handshake timed out")), a.timeoutMs ?? HANDSHAKE_TIMEOUT_MS);
    conn.onClose = (info) => settle(new RelayConnectError(info.kind, info.code, info.reason || "relay closed during handshake"));
    conn.onFrame = (f) => {
      if (state !== "wait-accept" || !sidEq(f.sid)) return;
      if (f.type === FrameType.CLOSE) return settle(new RelayConnectError(closeKindOfFrame(f.payload), 0, "peer refused the session"));
      if (f.type !== FrameType.ACCEPT) return settle(new RelayConnectError("protocol", 0, "unexpected frame during handshake"));
      try {
        hs.readMessage(f.payload);
        let sas: string | null = null;
        if (a.pattern !== "IK") {
          // XX and XXpsk3 have a third message from the initiator; it travels in a DATA frame.
          const m3 = hs.writeMessage(new Uint8Array(0));
          conn.send(FrameType.DATA, sid, m3);
        }
        if (!hs.isFinished()) throw new Error("NOISE_NOT_FINISHED");
        if (a.pattern !== "IK") sas = hs.comparisonNumber();
        const remoteStatic = hs.remoteStatic();
        if (!remoteStatic) throw new Error("NOISE_HANDSHAKE");
        const session = hs.intoSession();
        settle(null, { session, sid, remoteStatic, sas, early });
      } catch (e) {
        try {
          conn.send(FrameType.CLOSE, sid, new Uint8Array([5]));
        } catch {
          /* socket gone */
        }
        const msg = e instanceof Error ? e.message : String(e);
        settle(new RelayConnectError(/MISMATCH/.test(msg) ? "unauthorized" : "protocol", 0, msg.slice(0, 80)));
      }
    };
    conn.send(FrameType.OPEN, sid, open);
  });
}

export function hexToId(hex: string): Uint8Array {
  const b = fromHex(hex);
  if (b.length !== 16) throw new Error("BAD_ID");
  return b;
}
