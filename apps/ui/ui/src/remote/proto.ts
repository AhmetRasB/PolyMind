// Typed facade over the pm-remote-proto WASM module (docs/REMOTE_CONTRACTS.md section 1).
// The module is loaded lazily: nothing here touches WebAssembly until `loadProto()` is called.
import type * as Wasm from "./wasm/pm_remote_proto.js";

export const FrameType = {
  HELLO: 0x01,
  AUTH: 0x02,
  OPEN: 0x10,
  ACCEPT: 0x11,
  DATA: 0x12,
  CLOSE: 0x13,
  PING: 0x20,
  PONG: 0x21,
  PUSH_HINT: 0x30,
} as const;

export const CloseReason = {
  NORMAL: 0,
  REVOKED: 1,
  UNAUTHORIZED: 2,
  NOT_FOUND: 3,
  RATE_LIMITED: 4,
  PROTOCOL: 5,
  OVERLOADED: 6,
  TIMEOUT: 7,
  REPLACED: 8,
} as const;

export const CLOSE_REASON_NAMES = [
  "NORMAL",
  "REVOKED",
  "UNAUTHORIZED",
  "NOT_FOUND",
  "RATE_LIMITED",
  "PROTOCOL",
  "OVERLOADED",
  "TIMEOUT",
  "REPLACED",
] as const;

export type NoisePattern = "XXpsk3" | "IK" | "XX";

export type ProtoModule = typeof Wasm;
export type ProtoSession = Wasm.Session;
export type ProtoHandshake = Wasm.Handshake;
export type ProtoKeypair = Wasm.Keypair;

export type ProtoConstants = {
  tunnelChunk: number;
  remoteMaxMessage: number;
  maxFrame: number;
  [k: string]: unknown;
};

export type Loader = () => Promise<ProtoModule>;

let cached: Promise<ProtoModule> | null = null;

/** Default loader: dynamic import of the wasm-bindgen glue, then streaming instantiate of the .wasm next to it. */
export const defaultLoader: Loader = async () => {
  const mod = await import("./wasm/pm_remote_proto.js");
  await mod.default();
  return mod;
};

export function loadProto(loader: Loader = defaultLoader): Promise<ProtoModule> {
  if (!cached) {
    cached = loader().catch((err) => {
      cached = null;
      throw err;
    });
  }
  return cached;
}

/** Tests and Node tools install their own initialised module. */
export function setProtoForTests(mod: ProtoModule | null): void {
  cached = mod ? Promise.resolve(mod) : null;
}

export function errorCode(err: unknown): string {
  const msg = err instanceof Error ? err.message : String(err);
  const m = /^([A-Z][A-Z0-9_]+)/.exec(msg);
  return m ? m[1]! : "UNKNOWN";
}

export function b64u(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function fromB64u(text: string): Uint8Array {
  const pad = text.length % 4 === 0 ? "" : "=".repeat(4 - (text.length % 4));
  const bin = atob(text.replace(/-/g, "+").replace(/_/g, "/") + pad);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

export function toHex(bytes: Uint8Array): string {
  let s = "";
  for (const b of bytes) s += b.toString(16).padStart(2, "0");
  return s;
}

export function fromHex(hex: string): Uint8Array {
  if (!/^([0-9a-f]{2})*$/i.test(hex)) throw new Error("BAD_HEX");
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

export function concatBytes(...parts: Uint8Array[]): Uint8Array {
  let n = 0;
  for (const p of parts) n += p.length;
  const out = new Uint8Array(n);
  let o = 0;
  for (const p of parts) {
    out.set(p, o);
    o += p.length;
  }
  return out;
}

export function equalBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  let d = 0;
  for (let i = 0; i < a.length; i++) d |= a[i]! ^ b[i]!;
  return d === 0;
}
