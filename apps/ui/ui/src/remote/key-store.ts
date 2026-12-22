// Key and session storage for the phone client.
//
// What is protected and what is not (be honest about it, see remote-dev/README.md):
//  * Device private keys (Ed25519 seed + X25519 static) are never stored in clear. They are encrypted with an AES-GCM
//    CryptoKey created with `extractable: false` and kept in IndexedDB next to the ciphertext. A copy of the IndexedDB
//    files (backup, forensic image, a different origin) does not yield the key material.
//  * Script running on THIS origin (an XSS or a tampered PWA bundle) can still ask the browser to decrypt, because the
//    non-extractable key is usable by the page. That is why the CSP is strict and the app host must be separate from the
//    relay host. Non-extractable does not mean hardware-backed (Safari/Chrome may or may not use a secure enclave).
//  * Access and refresh tokens are stored as they are (they are short-lived or revocable). No cookies, no localStorage.
//  * The key store is keyed by relay origin, so a link that points at another relay never reuses tokens of this one.

import type { SessionStore, StoredSession } from "./relay-client.ts";

export interface KV {
  get<T = unknown>(key: string): Promise<T | undefined>;
  set(key: string, value: unknown): Promise<void>;
  del(key: string): Promise<void>;
  keys(): Promise<string[]>;
}

export class MemoryKV implements KV {
  readonly map = new Map<string, unknown>();
  async get<T>(key: string) {
    const v = this.map.get(key);
    return v as T | undefined;
  }
  async set(key: string, value: unknown) {
    this.map.set(key, value);
  }
  async del(key: string) {
    this.map.delete(key);
  }
  async keys() {
    return [...this.map.keys()];
  }
}

export class IndexedDbKV implements KV {
  private db: Promise<IDBDatabase> | null = null;
  constructor(private readonly name = "polymind-remote", private readonly factory: IDBFactory = indexedDB) {}
  private open(): Promise<IDBDatabase> {
    this.db ??= new Promise((resolve, reject) => {
      const req = this.factory.open(this.name, 1);
      req.onupgradeneeded = () => req.result.createObjectStore("kv");
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    });
    return this.db;
  }
  private async tx<T>(mode: IDBTransactionMode, fn: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
    const db = await this.open();
    return new Promise<T>((resolve, reject) => {
      const req = fn(db.transaction("kv", mode).objectStore("kv"));
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    });
  }
  get<T>(key: string) {
    return this.tx("readonly", (s) => s.get(key)) as Promise<T | undefined>;
  }
  async set(key: string, value: unknown) {
    await this.tx("readwrite", (s) => s.put(value, key));
  }
  async del(key: string) {
    await this.tx("readwrite", (s) => s.delete(key));
  }
  async keys() {
    return (await this.tx("readonly", (s) => s.getAllKeys())) as string[];
  }
}

export type DeviceKeyMaterial = { ed25519Seed: Uint8Array; x25519Private: Uint8Array };

export type PinnedComputer = {
  id: string;
  name: string;
  x25519Pub: string; // base64url, pinned from the QR or the confirmed short-code pairing
  ed25519Pub: string;
  pairedAt: number;
  lastConnectedAt?: number;
  /** When this computer closed the session as "revoked" (it removed this phone). Pairing again replaces the record. */
  removedAt?: number;
};

export type DeviceRecord = { deviceId: string; accountId: string; name: string };

const WRAP_KEY = "wrap-key";

export class KeyStore {
  constructor(
    private readonly kv: KV,
    private readonly subtle: SubtleCrypto | undefined = globalThis.crypto?.subtle,
    private readonly random: (n: number) => Uint8Array = (n) => globalThis.crypto.getRandomValues(new Uint8Array(n)),
  ) {}

  private wrapKeyP: Promise<CryptoKey> | null = null;

  /** One wrap key per store. Concurrent first calls share one promise: two generated keys would leave keys sealed with the
   *  overwritten one undecryptable. A failed attempt is not cached, so the next call tries again. */
  private wrapKey(): Promise<CryptoKey> {
    this.wrapKeyP ??= (async () => {
      if (!this.subtle) throw new Error("WEBCRYPTO_UNAVAILABLE");
      const existing = await this.kv.get<CryptoKey>(WRAP_KEY);
      if (existing) return existing;
      const key = await this.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
      await this.kv.set(WRAP_KEY, key);
      return key;
    })().catch((e) => {
      this.wrapKeyP = null;
      throw e;
    });
    return this.wrapKeyP;
  }

  private async seal(plain: Uint8Array): Promise<{ iv: Uint8Array; ct: Uint8Array }> {
    const key = await this.wrapKey();
    const iv = this.random(12);
    const ct = new Uint8Array(await this.subtle!.encrypt({ name: "AES-GCM", iv: iv as BufferSource }, key, plain as BufferSource));
    return { iv, ct };
  }

  private async unseal(rec: { iv: Uint8Array; ct: Uint8Array }): Promise<Uint8Array> {
    const key = await this.wrapKey();
    return new Uint8Array(await this.subtle!.decrypt({ name: "AES-GCM", iv: rec.iv as BufferSource }, key, rec.ct as BufferSource));
  }

  // ---- device keys per relay origin
  async loadDeviceKeys(origin: string): Promise<DeviceKeyMaterial | null> {
    const rec = await this.kv.get<{ iv: Uint8Array; ct: Uint8Array }>(`keys:${origin}`);
    if (!rec) return null;
    const plain = await this.unseal(rec);
    return { ed25519Seed: plain.slice(0, 32), x25519Private: plain.slice(32, 64) };
  }
  async saveDeviceKeys(origin: string, k: DeviceKeyMaterial): Promise<void> {
    const plain = new Uint8Array(64);
    plain.set(k.ed25519Seed, 0);
    plain.set(k.x25519Private, 32);
    await this.kv.set(`keys:${origin}`, await this.seal(plain));
  }
  async hasDeviceKeys(origin: string): Promise<boolean> {
    return (await this.kv.get(`keys:${origin}`)) !== undefined;
  }

  // ---- device enrolment record
  getDevice(origin: string) {
    return this.kv.get<DeviceRecord>(`device:${origin}`);
  }
  setDevice(origin: string, rec: DeviceRecord) {
    return this.kv.set(`device:${origin}`, rec);
  }

  // ---- pinned computers
  async listComputers(origin: string): Promise<PinnedComputer[]> {
    return (await this.kv.get<PinnedComputer[]>(`computers:${origin}`)) ?? [];
  }
  async pinComputer(origin: string, c: PinnedComputer): Promise<void> {
    const list = (await this.listComputers(origin)).filter((x) => x.id !== c.id);
    list.push(c);
    await this.kv.set(`computers:${origin}`, list);
  }
  async touchComputer(origin: string, id: string, at: number): Promise<void> {
    const list = await this.listComputers(origin);
    const c = list.find((x) => x.id === id);
    if (c) {
      c.lastConnectedAt = at;
      // A connection that worked proves the computer still knows this phone.
      delete c.removedAt;
      await this.kv.set(`computers:${origin}`, list);
    }
  }
  /** Marks a computer as having removed this phone; false when it is not pinned here. */
  async markComputerRemoved(origin: string, id: string, at: number): Promise<boolean> {
    const list = await this.listComputers(origin);
    const c = list.find((x) => x.id === id);
    if (!c) return false;
    c.removedAt = at;
    await this.kv.set(`computers:${origin}`, list);
    return true;
  }
  /** Marks every pinned computer as removed (this phone's key was revoked on the relay); returns how many changed. */
  async markAllComputersRemoved(origin: string, at: number): Promise<number> {
    const list = await this.listComputers(origin);
    let n = 0;
    for (const c of list) {
      if (!c.removedAt) {
        c.removedAt = at;
        n++;
      }
    }
    if (n) await this.kv.set(`computers:${origin}`, list);
    return n;
  }
  async forgetComputer(origin: string, id: string): Promise<void> {
    await this.kv.set(`computers:${origin}`, (await this.listComputers(origin)).filter((x) => x.id !== id));
  }

  // ---- misc settings
  getSetting<T>(name: string) {
    return this.kv.get<T>(`setting:${name}`);
  }
  setSetting(name: string, v: unknown) {
    return this.kv.set(`setting:${name}`, v);
  }

  // ---- session store for the relay client
  sessionStore(origin: string): SessionStore {
    const key = `session:${origin}`;
    return {
      load: async () => (await this.kv.get<StoredSession>(key)) ?? null,
      save: (s) => this.kv.set(key, s),
      clear: () => this.kv.del(key),
    };
  }

  /** Remove everything for one relay (sign-out everywhere on this phone, "forget this phone"), including the local activity
   *  log and the chosen phone name. Keeps the wrap key. */
  async wipeRelay(origin: string): Promise<void> {
    for (const p of ["keys", "device", "computers", "session", "setting:activity", "setting:phoneName"]) await this.kv.del(`${p}:${origin}`);
  }

  /** Drop the device identity and pinned computers but keep the signed-in session (account changed or key revoked). */
  async wipeIdentity(origin: string): Promise<void> {
    for (const p of ["keys", "device", "computers"]) await this.kv.del(`${p}:${origin}`);
  }
}
