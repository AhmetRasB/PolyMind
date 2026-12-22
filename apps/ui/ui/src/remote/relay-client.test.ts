import { describe, expect, it } from "vitest";
import { MemoryKV, KeyStore, IndexedDbKV } from "./key-store.ts";
import { MemorySessionStore, RelayClient, RelayError, isLocalHost, pollUntilApproved, relayOriginForHost, relayWsUrl } from "./relay-client.ts";
import { defaultDeviceName } from "./device.ts";

type Call = { method: string; url: string; headers: Record<string, string>; body: unknown };

function fakeRelay(handler: (c: Call) => { status?: number; json?: unknown; headers?: Record<string, string> }) {
  const calls: Call[] = [];
  const fetchImpl = (async (url: string, init: RequestInit) => {
    const c: Call = { method: init.method ?? "GET", url, headers: init.headers as Record<string, string>, body: init.body ? JSON.parse(String(init.body)) : undefined };
    calls.push(c);
    const r = handler(c);
    return new Response(JSON.stringify(r.json ?? {}), { status: r.status ?? 200, headers: r.headers });
  }) as unknown as typeof fetch;
  return { calls, fetchImpl };
}

const session = (n: number, over: Record<string, unknown> = {}) => ({
  account_id: "a".repeat(32),
  token_type: "Bearer",
  access_token: `pma_${n}`,
  access_expires_in: 900,
  refresh_token: `pmr_${n}`,
  refresh_expires_in: 2592000,
  terms_required: false,
  terms_version: "v1",
  ...over,
});

describe("RelayClient", () => {
  it("logout ends the session here in any case and says whether the relay was told (S2-145)", async () => {
    const told = fakeRelay(() => ({ json: { ok: true } }));
    const a = new RelayClient({ baseUrl: "http://127.0.0.1:8100", store: new MemorySessionStore(), fetchImpl: told.fetchImpl, now: () => 0 });
    await a.adopt(session(1) as never);
    expect(await a.logout()).toBe(true);
    expect(await a.currentSession()).toBeNull();
    // offline: signed out here, but the relay session stays until it expires, so the page must say so
    const offline = (async () => {
      throw new TypeError("Failed to fetch");
    }) as unknown as typeof fetch;
    const b = new RelayClient({ baseUrl: "http://127.0.0.1:8100", store: new MemorySessionStore(), fetchImpl: offline, now: () => 0 });
    await b.adopt(session(2) as never);
    expect(await b.logout()).toBe(false);
    expect(await b.currentSession()).toBeNull();
    // a session the relay no longer knows counts as told
    const gone = fakeRelay(() => ({ status: 401, json: { error: { code: "UNAUTHORIZED", message: "x" } } }));
    const c = new RelayClient({ baseUrl: "http://127.0.0.1:8100", store: new MemorySessionStore(), fetchImpl: gone.fetchImpl, now: () => 0 });
    await c.adopt(session(3) as never);
    expect(await c.logout()).toBe(true);
  });

  it("refuses a plain-http relay except on loopback and never puts tokens in the URL", async () => {
    expect(() => new RelayClient({ baseUrl: "http://relay.example.org", store: new MemorySessionStore() })).toThrow();
    expect(isLocalHost("127.0.0.1:8100")).toBe(true);
    expect(relayOriginForHost("relay.example.org")).toBe("https://relay.example.org");
    expect(relayOriginForHost("localhost:8100")).toBe("http://localhost:8100");
    expect(relayWsUrl("https://relay.example.org", "phone")).toBe("wss://relay.example.org/v1/ws?role=phone");
    const f = fakeRelay(() => ({ json: { devices: [] } }));
    const store = new MemorySessionStore();
    const c = new RelayClient({ baseUrl: "http://127.0.0.1:8100", store, fetchImpl: f.fetchImpl, now: () => 0 });
    await c.adopt(session(1) as never);
    await c.listDevices();
    expect(f.calls[0]!.url).toBe("http://127.0.0.1:8100/v1/devices");
    expect(f.calls[0]!.url).not.toMatch(/pma_|token/);
    expect(f.calls[0]!.headers.Authorization).toBe("Bearer pma_1");
  });

  it("refreshes before expiry and once after TOKEN_EXPIRED, single flight", async () => {
    let t = 0;
    let refreshes = 0;
    const f = fakeRelay((c) => {
      if (c.url.endsWith("/v1/auth/refresh")) {
        refreshes++;
        return { json: { session: session(refreshes + 1) } };
      }
      if (c.headers.Authorization === "Bearer pma_1") return { status: 401, json: { error: { code: "TOKEN_EXPIRED", message: "x" } } };
      return { json: { devices: [] } };
    });
    const c = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: f.fetchImpl, now: () => t });
    await c.adopt(session(1) as never);
    await c.listDevices(); // 401 TOKEN_EXPIRED -> refresh -> retry
    expect(refreshes).toBe(1);
    expect(f.calls.at(-1)!.headers.Authorization).toBe("Bearer pma_2");
    t += 890_000; // within the 30 s skew
    await Promise.all([c.listDevices(), c.listDevices()]);
    expect(refreshes).toBe(2); // one shared refresh
  });

  it("drops the session and reports it when the refresh token was reused", async () => {
    let out = "";
    const f = fakeRelay(() => ({ status: 401, json: { error: { code: "SESSION_REVOKED", message: "x" } } }));
    const store = new MemorySessionStore();
    const c = new RelayClient({ baseUrl: "http://localhost:1", store, fetchImpl: f.fetchImpl, now: () => 0, onSignedOut: (r) => (out = r) });
    await c.adopt(session(1, { access_expires_in: 1 }) as never);
    await expect(c.listDevices()).rejects.toMatchObject({ code: "SESSION_REVOKED" });
    expect(out).toBe("revoked");
    expect(store.value).toBeNull();
  });

  it("surfaces stable error codes, retry-after and network failures", async () => {
    const f = fakeRelay(() => ({ status: 429, json: { error: { code: "RATE_LIMITED", message: "slow", details: { scope: "ip", retry_after: 7 } } }, headers: { "Retry-After": "7" } }));
    const c = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: f.fetchImpl });
    const e = (await c.githubStart("v1").catch((x) => x)) as RelayError;
    expect(e.code).toBe("RATE_LIMITED");
    expect(e.retryAfter).toBe(7);
    expect(e.details.scope).toBe("ip");
    const dead = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: (async () => { throw new TypeError("fail"); }) as never });
    expect(((await dead.githubStart().catch((x) => x)) as RelayError).isNetwork).toBe(true);
  });

  it("poll honours slow_down and pending, survives a network blip, stores the approved session", async () => {
    const seq = [{ json: { status: "pending", interval: 2 } }, { json: { status: "slow_down", interval: 9 } }, { json: { status: "approved", session: session(5, { terms_required: true }) } }];
    let i = 0;
    let blip = true;
    const f = fakeRelay(() => {
      if (blip) {
        blip = false;
        throw new TypeError("offline");
      }
      return seq[i++]!;
    });
    const store = new MemorySessionStore();
    const c = new RelayClient({ baseUrl: "http://localhost:1", store, fetchImpl: f.fetchImpl, now: () => 0 });
    const waits: number[] = [];
    const s = await pollUntilApproved(c, "github", "req1", { interval: 5, sleep: async (ms) => void waits.push(ms) });
    expect(waits).toEqual([5000, 5000, 2000, 9000]);
    expect(s.termsRequired).toBe(true);
    expect(store.value!.accessToken).toBe("pma_5");
  });

  it("sends terms_version only when given and treats TERMS_REQUIRED as an error to show the checkbox screen", async () => {
    const f = fakeRelay((c) => (c.body && (c.body as { terms_version?: string }).terms_version ? { json: { request_id: "r", user_code: "ABCD-1234", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 5 } } : { status: 403, json: { error: { code: "TERMS_REQUIRED", message: "x", details: { current_terms_version: "v2" } } } }));
    const c = new RelayClient({ baseUrl: "http://localhost:1", store: new MemorySessionStore(), fetchImpl: f.fetchImpl });
    const e = (await c.emailStart("a@b.c").catch((x) => x)) as RelayError;
    expect(e.code).toBe("TERMS_REQUIRED");
    expect(e.details.current_terms_version).toBe("v2");
    const ok = await c.githubStart("v2");
    expect(ok.user_code).toBe("ABCD-1234");
    expect(f.calls.at(-1)!.body).toEqual({ terms_version: "v2" });
  });
});

describe("KeyStore", () => {
  it("never stores device private keys in the clear and round-trips them", async () => {
    const kv = new MemoryKV();
    const ks = new KeyStore(kv);
    const seed = crypto.getRandomValues(new Uint8Array(32));
    const priv = crypto.getRandomValues(new Uint8Array(32));
    await ks.saveDeviceKeys("https://r", { ed25519Seed: seed, x25519Private: priv });
    const raw = (await kv.get<{ iv: Uint8Array; ct: Uint8Array }>("keys:https://r"))!;
    const all = Buffer.from(raw.ct).toString("hex");
    expect(all).not.toContain(Buffer.from(seed).toString("hex"));
    expect(all).not.toContain(Buffer.from(priv).toString("hex"));
    const wrap = await kv.get<CryptoKey>("wrap-key");
    expect(wrap!.extractable).toBe(false);
    await expect(crypto.subtle.exportKey("raw", wrap!)).rejects.toThrow();
    const back = (await ks.loadDeviceKeys("https://r"))!;
    expect(back.ed25519Seed).toEqual(seed);
    expect(back.x25519Private).toEqual(priv);
    expect(await ks.loadDeviceKeys("https://other")).toBeNull(); // keyed per relay origin
  });

  it("pins computers per relay and wipes one relay without touching another", async () => {
    const ks = new KeyStore(new MemoryKV());
    await ks.pinComputer("https://a", { id: "1", name: "Mac", x25519Pub: "k", ed25519Pub: "e", pairedAt: 1 });
    await ks.pinComputer("https://a", { id: "1", name: "Mac 2", x25519Pub: "k", ed25519Pub: "e", pairedAt: 2 });
    await ks.pinComputer("https://b", { id: "9", name: "Other", x25519Pub: "k", ed25519Pub: "e", pairedAt: 3 });
    expect((await ks.listComputers("https://a")).map((c) => c.name)).toEqual(["Mac 2"]);
    await ks.saveDeviceKeys("https://a", { ed25519Seed: new Uint8Array(32), x25519Private: new Uint8Array(32) });
    await ks.wipeRelay("https://a");
    expect(await ks.listComputers("https://a")).toEqual([]);
    expect(await ks.hasDeviceKeys("https://a")).toBe(false);
    expect((await ks.listComputers("https://b")).length).toBe(1);
  });

  it("session store is per relay", async () => {
    const ks = new KeyStore(new MemoryKV());
    const a = ks.sessionStore("https://a");
    await a.save({ accountId: "x", accessToken: "t", accessExpiresAt: 1, refreshToken: "r", refreshExpiresAt: 2, termsRequired: false, termsVersion: "v" });
    expect((await a.load())!.accessToken).toBe("t");
    expect(await ks.sessionStore("https://b").load()).toBeNull();
    await a.clear();
    expect(await a.load()).toBeNull();
  });

  it("IndexedDbKV exists as the production backend", () => {
    expect(typeof IndexedDbKV).toBe("function");
  });
});

describe("device naming", () => {
  it("derives a readable default name", () => {
    expect(defaultDeviceName("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit Version/17.0 Mobile Safari/604.1")).toBe("iPhone (Safari)");
    expect(defaultDeviceName("Mozilla/5.0 (Linux; Android 14) AppleWebKit Chrome/120 Mobile Safari/537.36")).toBe("Android (Chrome)");
  });
});

describe("RelayError", () => {
  it("only a failed fetch is a network error (local refusals also carry status 0)", () => {
    expect(new RelayError(0, "NETWORK", "x").isNetwork).toBe(true);
    expect(new RelayError(0, "ABORTED", "x").isNetwork).toBe(false);
    expect(new RelayError(0, "INSECURE_RELAY", "x").isNetwork).toBe(false);
    expect(new RelayError(503, "MAIL_UNAVAILABLE", "x").isNetwork).toBe(false);
  });
});
