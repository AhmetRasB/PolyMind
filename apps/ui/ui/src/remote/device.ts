// Phone identity: generate keys once per relay, enrol the device with the account (idempotent). Enrolment happens when
// pairing starts, not at sign-in: a phone that signs in and never pairs leaves nothing at the relay (and the relay drops a
// phone that enrolled but did not pair within a few minutes, docs/REMOTE_CONTRACTS.md 2.5).
import type { KeyStore, DeviceKeyMaterial } from "./key-store.ts";
import type { ProtoModule } from "./proto.ts";
import { b64u } from "./proto.ts";
import { RelayError, type RelayClient } from "./relay-client.ts";

export type PhoneIdentity = {
  deviceId: string; // 32 hex
  accountId: string;
  name: string;
  keys: DeviceKeyMaterial;
  ed25519Pub: Uint8Array;
  x25519Pub: Uint8Array;
};

export function defaultDeviceName(ua: string = typeof navigator === "undefined" ? "" : navigator.userAgent): string {
  const os = /iPhone/.test(ua) ? "iPhone" : /iPad/.test(ua) ? "iPad" : /Android/.test(ua) ? "Android" : /Mac/.test(ua) ? "Mac" : /Windows/.test(ua) ? "Windows" : /Linux/.test(ua) ? "Linux" : "Phone";
  const br = /Edg\//.test(ua) ? "Edge" : /Firefox\//.test(ua) ? "Firefox" : /Chrome\//.test(ua) ? "Chrome" : /Safari\//.test(ua) ? "Safari" : "browser";
  return `${os} (${br})`;
}

function derivePublics(proto: ProtoModule, keys: DeviceKeyMaterial) {
  const sk = proto.DeviceSigningKey.fromSeed(keys.ed25519Seed);
  const kp = proto.Keypair.fromPrivate(keys.x25519Private);
  const out = { ed25519Pub: sk.publicKey(), x25519Pub: kp.publicKey() };
  sk.free();
  kp.free();
  return out;
}

function generateKeys(proto: ProtoModule): DeviceKeyMaterial {
  const sk = proto.DeviceSigningKey.generate();
  const kp = proto.Keypair.generate();
  const keys = { ed25519Seed: sk.seed(), x25519Private: kp.privateKey() };
  sk.free();
  kp.free();
  return keys;
}

/** The identity this phone already has for `accountId` on this relay, read locally (no network); null if none. */
export async function loadPhoneIdentity(args: { proto: ProtoModule; store: KeyStore; origin: string; accountId: string }): Promise<PhoneIdentity | null> {
  const rec = await args.store.getDevice(args.origin);
  if (!rec || rec.accountId !== args.accountId) return null;
  const keys = await args.store.loadDeviceKeys(args.origin);
  if (!keys) return null;
  return { deviceId: rec.deviceId, accountId: rec.accountId, name: rec.name, keys, ...derivePublics(args.proto, keys) };
}

export async function enrollPhone(args: {
  proto: ProtoModule;
  store: KeyStore;
  client: RelayClient;
  origin: string;
  accountId: string;
  name?: string;
}): Promise<PhoneIdentity> {
  const { proto, store, client, origin, accountId } = args;
  const rec = await store.getDevice(origin);
  if (rec && rec.accountId !== accountId) await store.wipeIdentity(origin);
  const wanted = await store.getSetting<string>(`phoneName:${origin}`);
  const name = (args.name ?? (rec && rec.accountId === accountId ? rec.name : wanted || defaultDeviceName())).slice(0, 64);

  for (let attempt = 0; attempt < 2; attempt++) {
    let keys = await store.loadDeviceKeys(origin);
    if (!keys) {
      keys = generateKeys(proto);
      await store.saveDeviceKeys(origin, keys);
    }
    const pubs = derivePublics(proto, keys);
    try {
      const { device } = await client.enrollDevice({ kind: "phone", name, ed25519_pub: b64u(pubs.ed25519Pub), x25519_pub: b64u(pubs.x25519Pub) });
      await store.setDevice(origin, { deviceId: device.id, accountId, name: device.name });
      return { deviceId: device.id, accountId, name: device.name, keys, ...pubs };
    } catch (e) {
      // A key the relay has revoked can never be enrolled again: throw it away and start with a new identity.
      if (e instanceof RelayError && e.code === "DEVICE_REVOKED" && attempt === 0) {
        await store.wipeIdentity(origin);
        continue;
      }
      throw e;
    }
  }
  throw new RelayError(0, "ENROLL_FAILED", "could not enrol this phone");
}
